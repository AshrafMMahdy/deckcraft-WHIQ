# WHIQ fork of DeckCraft — changes

Branch `whiq`. The White Hat IQ platform runs `deckcraft-cli mcp` headless, one process per caller
and document, behind a supervisor, with the read/write roots set to the chat's folder and the
author set to the caller. The agents are LLM agents in long unattended runs, so the owner's rule is
**no dead stops**: every limit is a recoverable answer, never a failure. This file lists every
change from upstream, why, and how it is tested. Upstream code was not reformatted; new work lives
in new files where it could.

Run everything: `cargo test` (workspace default members) — the contract suite is
`cargo test -p deckcraft-cli --test mcp_contract --test mcp_deck`. End-to-end smoke of the release
binary: `cargo build --release -p deckcraft-cli && python3 tests/mcp-contract/smoke.py`.

Build note: the binary embeds its fonts (Latin presentation faces with real italics, the Arabic
fallback, Japanese) from a [craft-fonts](https://github.com/storytold/craft-fonts) checkout; release
builds set `CRAFT_FONTS_DIR` and `CRAFT_FONTS_REQUIRED=1` — recipe in §9.

## 1. The shared "no dead stops" contract (MCP server)

| Contract item | What changed | Where | Test (`tests/mcp-contract/contract.rs`) |
|---|---|---|---|
| §1 errors | Every tool error is `structuredContent.error = {code, reason, next_step, …}` (`busy`, `evicted`, `too_large`, `not_found`, `invalid_argument`, `out_of_range`, `forbidden`, `no_document`, `unsupported`, `internal`, `failed`). `not_found` carries `candidates`: closest tool names, command ids, the shapes on the slide, similar file names. The text block reads `[code] reason` / `next_step: …`. | `crates/mcp/src/contract.rs`, `server.rs` | `errors_have_a_code_a_reason_and_a_next_step` |
| §2 nothing hangs | Calls run on one worker thread in order; the main thread keeps reading. A call that waited `--busy-after-ms` (8000) behind another is answered `busy` with `retry_after_ms`. `ping`, `tools/list`, `server_status`, `job_status`, `list_jobs` never wait. | `crates/mcp/src/runtime.rs` | `busy_comes_with_a_retry_time_and_status_answers_at_once` |
| §2 jobs | Opening a file of `--open-job-mb` (24) or more, and exporting every slide (PNG/JPEG `all`, PDF, GIF) of a deck of `--export-job-slides` (24) or more, run on a job thread (`async: true` forces it). The call returns `job_id` at once; `job_status` gives state, progress (per slide for images), `retry_after_ms` and the result, which stays in the job table (200 most recent) however late the client asks. Document tools answer `busy` (with the `job_id`) while a presentation is still opening. Exports work on a snapshot, so editing can go on. | `crates/mcp/src/jobs.rs`, `state.rs` | `long_work_runs_as_a_job` |
| §3 work is never lost | Unsaved work (dirty, or never saved) is written to `<name>.recovered-<YYYYMMDD-HHMMSS>.<ext>` in the write root (else the file's own folder, else the temp folder) on: idle eviction (`--idle-evict-secs`), memory pressure (`--max-memory-mb`, resident memory), the `evict` tool (for a supervisor), an internal failure (panic caught per call; the document stays open), SIGTERM / SIGINT / SIGHUP and Ctrl+C / Ctrl+Break / console close on Windows (`ctrlc` crate; if the worker is stuck the last snapshot is saved), the end of input, and `close_presentation`. The next answer names the file (`recovered_files`); a call on an evicted document answers `evicted` with "your work is auto-saved at X, call open_presentation on it". At start-up the write root is scanned for recovered files; `initialize` and `server_status` list them. Never deletes: a document that cannot be saved is not evicted. | `crates/mcp/src/autosave.rs`, `server.rs`, `runtime.rs` | `eviction_auto_saves_and_the_next_call_names_the_file`, `sigterm_saves_unsaved_work_and_the_next_run_names_it`, `an_internal_failure_saves_the_work_and_the_server_goes_on`, `end_of_input_keeps_unsaved_work` |
| §4 oversized results | Answers over `--max-result-bytes` (256 KiB) are cut at the largest array with `truncated: true`, `continue_from`, `total`, `truncated_path`, `next_step`; very long strings are shortened. `list_commands`, `inspect_document` (slides), `inspect_slide` (shapes), `batch`, `list_jobs` take `offset` / `limit`. `render_slide` images over 6 MiB are re-rendered at a smaller scale with a warning (`path` writes a full-size PNG instead). | `contract.rs` (`trim`, `page`), `server.rs` | `oversized_results_are_trimmed_and_continue` |
| §4 server_status | New read-only tool: version, protocol, pid, uptime, author, resident memory and limit, roots, open documents (title, path, slides, dirty), jobs, the call running now, idle time, busy count, recovered files, evicted documents, limits. Answers from shared state, never waits. | `server.rs` (`status_value`) | `oversized_results_are_trimmed_and_continue`, `busy_…` |
| §5 forgiving inputs | Tool names in any spelling (`renderSlide`, `Render-Slide`, `open`→`open_presentation`); argument names case- and separator-insensitive (`keep_going`→`keepGoing`, `file`→`path`); numbers and booleans given as strings coerced; command ids forgiving (`Slide.New`, `slide_new`). Unknown arguments are **warnings** on a successful call (upstream refused them; `crates/mcp/src/tests.rs` updated accordingly). | `contract.rs` (`resolve_tool`, `resolve_command`, `normalize_args`) | `inputs_are_forgiving`; unit tests in `contract.rs` |
| §6 paths, atomic saves, OLD_ | Upstream confinement kept (`--automation-read-root/--automation-write-root`, links followed, symlink escapes refused). Relative paths now resolve inside the write root (the server's working folder). Saves stay temp + fsync + rename, now also fsync of the folder; an existing file is never replaced silently: it is renamed `OLD_<name>` (`OLD_2_<name>`… if taken) first and the answer lists `previous_files_renamed` and a `notice`; `overwrite: true` replaces. Applies to every write a call makes (save, export, PNG sequences, PDF, build_deck, recovered files). Answers report absolute paths. | `crates/engine/src/io.rs` (`keep_previous`, `old_name_for`), `apps/deckcraft-cli/src/main.rs` | `saves_keep_the_previous_file_as_old`, `paths_are_confined_to_the_roots`, upstream `mcp_roots.rs` |
| §7 caller identity | `--author NAME` at start; every tool takes `caller`. Comments are authored by it; saving sets `lastModifiedBy` (and `creator` when empty) in `docProps/core.xml`; `build_deck` sets both. | `server.rs`, `tools.rs` | `the_caller_is_named_on_comments_and_files` |
| §8 annotations | `readOnlyHint` only on reads (`list_commands`, `inspect_*`, `render_slide`, `screenshot`, `server_status`, `job_status`, `list_jobs`); `destructiveHint` on tools that can delete or overwrite (`run_command`, `batch`, `call_app`, `key`, `pointer`, `type_text`, `save_presentation`, `export`, `build_deck`, `set_text`, `adopt_template`, `close_presentation`); `idempotentHint` on reads, `go_to_slide`, `select`, `select_tool`, `set_text`, `adopt_template`. `structuredContent` on every result (an object; arrays come as `{result: […]}`). | `crates/mcp/src/tools.rs` | `annotations_tell_reads_from_writes` (and every answer in the suite is checked by `common::Mcp`) |
| §10 bidi | A paragraph with no direction of its own takes its base direction from its first strong character (UAX #9 P2/P3): Arabic is RTL and right-aligned unless the paragraph aligns itself — in layout (`crates/text`) and in the saved file (`a:pPr rtl="1" algn="r"`, `crates/pptx` writer), so PowerPoint shows it the same. Arabic shaping and the Arabic fallback font come from upstream (harfrust, Noto Sans Arabic via craft-fonts); the vector PDF keeps Arabic as shaped, real text (§6 below). | `crates/text/src/lib.rs` (`shape_para`), `crates/pptx/src/write/dml.rs` (`paragraph`) | `arabic_paragraphs_are_right_to_left_by_default` |

Other server changes: `close_presentation` (auto-saves unsaved work first) and `evict` tools;
`Backend` gained `session()` / `automation_roots()` (default `None`) and is `Send`;
`Server::serve` now takes ownership and runs the concurrent runtime; `Server::handle_line` is
unchanged for in-process use. New CLI flags: `--author`, `--busy-after-ms`, `--idle-evict-secs`,
`--max-memory-mb`, `--max-result-bytes`, `--open-job-mb`, `--export-job-slides` (`deckcraft-cli
help mcp`). Test hooks (`_delay_ms`, `_panic` arguments) work only with
`DECKCRAFT_MCP_TEST_HOOKS=1`. New dependencies of `deckcraft-mcp`: `chrono` (workspace),
`memory-stats`, `ctrlc` (MIT/Apache-2.0).

## 2. (Removed) build_deck

`build_deck` (engine command `deck.build`), a whole deck from a JSON spec in the platform's nine fixed layouts, was removed in
item 63.3 (2026-12-09): a deck is made PowerPoint's way. See the last section.

## 3. (Removed in item 64) The overlay vocabulary on pictures; placing in percent of a shape

`picture.overlay` (rows of our own — shape, x, y, w, h in percent of the picture, colour, label — drawn as shapes) went in item 64
(owner, 2026-12-10, finding A2): a mark on a picture is drawn as in PowerPoint, with the shape commands. What it gave that they did
not, placing in percent of the picture, is an option of inserting: `shape.insert`, `insert.textBox` and `shape.freeform` take
`percentOf: <shape id>` (the `rect`, or the freeform's `points`, in percent of that shape's box) and, on a picture, `relativeTo:
image` (the visible picture inside a letterboxed box, padded by a negative crop as PowerPoint's Crop > Fit writes it). See the
item 64 entry below.

- **D4 (owner, 2026-11-02) — a picture keeps its aspect ratio, as in PowerPoint.** `insert_picture` and `set_bounds` on a
  picture lock the ratio by default (the engine's `lockAspect`, never set by the tools before): one side given, the other
  follows; both given, the width wins and the answer's `note` says the height asked for was not used and that
  `unlock_aspect: true` sets both freely (warning that a large change of shape squeezes or stretches the photo). With
  `unlock_aspect: true` both sides apply as given and the answer notes the change of shape. `insert_picture` with only a
  width (or only x/y) used to ignore the size and position and drop the picture at the default place; it now inserts at
  the picture's own size and applies them. Other shapes resize freely as before. Answers carry the picture's `box`.

Tests: `crates/mcp/tests/whiq_picture_aspect.rs` (width-only insert, both sides locked, width-only resize, unlocked, a
non-picture shape).

## 4. Theme adoption from a company template, `.potx`

- A deck from a company template is made as in PowerPoint (since item 63.3, when `build_deck {template}` went): `open` the
  .pptx / .potx, new slides on its layouts (titles and content in the template's own placeholders, at its sizes), `save` as a
  .pptx (a presentation, not a template).
- `adopt_template {path}` (command `design.adoptTemplate`) restyles an open deck: the template's
  masters and layouts replace the deck's (ids moved past the deck's, master media copied and
  remapped), each slide moves to the template layout of the same kind (else the same name).
- `.potx` save writes `application/vnd.openxmlformats-officedocument.presentationml.template.main+xml`
  (upstream writer, now exercised by the tests).
- Test: `a_deck_built_from_a_company_template_takes_its_theme_masters_and_layouts` (template made
  with a custom palette and fonts, a logo on its master and a renamed layout; checks the content
  type, theme XML, master picture, layout names and that slides sit on the template's layouts).

## 5. Export and lossless in-place editing

- Export (upstream, now covered by the contract suite): slide PNG at any scale (`scale: 0.5` →
  480 × 270), every slide (as a job for big decks), PDF (slides / notes / handouts; vector artwork
  with real text since round 2, see §6), outline text, GIF. Test:
  `export_png_at_a_scale_pdf_and_outline`.
- **Unmodelled parts survive an open → edit → save.** Upstream kept only custom XML, sensitivity
  labels and custom properties. The reader now also keeps every part the presentation or a slide
  links with a relationship it does not model (add-in data, printer settings, revision info,
  extension parts…), with everything those parts link in turn, as text or bytes, with their
  content types and original relationship ids; the writer links them again (kept ids when free —
  relationship ids are now always unique, `RelsOut::fresh_id`) and never over a part it wrote.
  Macros (`vbaProject`) are left out: a .pptx cannot carry them. Media, animations, embedded fonts,
  slide extension lists, opaque objects (SmartArt, OLE) were already modelled upstream; the test
  proves them. Files: `crates/pptx/src/read/mod.rs` (`foreign_parts`, `PRES_KNOWN_RELS`,
  `SLIDE_KNOWN_RELS`), `crates/pptx/src/write/mod.rs` (`write_kept`, `kept_name_ok`),
  `crates/pptx/src/opc.rs` (`add_with_id`, `has`), `crates/model/src/lib.rs` (`Slide.kept_parts`,
  `KeptPart.bytes`, `KeptPart.rel_id`). Test:
  `editing_in_place_keeps_media_animations_fonts_and_unknown_parts` (a customer copy with an
  embedded font, deck- and slide-level add-in parts and a slide extension; every part name kept,
  media/font/add-in bytes identical, the fade entrance and the extension still in the slide XML,
  relationships and content types back).

## 6. Vector PDF (round 2)

Slides are written as vector artwork with text as text, in every page layout (slides, notes pages,
handouts); `raster: true` (export / `file.export`) keeps the upstream picture-per-slide export with
its invisible text layer. How: the renderer now draws on a `Canvas` trait (`crates/render/src/canvas.rs`)
instead of `vello_cpu::RenderContext` directly — `RenderContext` implements it unchanged for pixels,
and a `Recorder` keeps the drawing as a display list (fills, strokes, layers, text runs).
`crates/pdf/src/vector.rs` writes the list: paths with solid colours and linear/radial/sweep
gradients (spread modes, paint transforms), strokes (width, caps, joins, dashes), clip and opacity
layers, pictures as embedded images at the export `dpi` (tiled and mirrored fills included), and
text runs as glyphs of the embedded font subset with a ToUnicode map built from the run's logical
characters (search, select, copy; Arabic stays shaped and joined, marks placed by glyph offsets).
What PDF cannot express — blur filters (shadows, glows, soft edges), masks, non-normal blend modes,
picture-painted strokes — is painted to pixels for just that layer and placed as an image under the
vector artwork. Links (URLs and slide jumps) and bookmarks are kept as before. The recorded list
replayed onto pixels matches the renderer (test), so nothing is drawn differently.
Tests: `crates/pdf/src/tests.rs` (`slides_are_vector_artwork_with_real_text_unless_raster`,
`a_recorded_slide_replays_like_the_rendered_one`, the upstream link/bookmark/notes/handout tests),
`tests/mcp-contract/deck.rs` (`export_png_at_a_scale_pdf_and_outline`: embedded fonts, no slide
pictures, `raster: true` still a picture per slide), the smoke script (pdftotext finds the text).
A 13-slide built deck: 37 KB vector vs ~1 MB raster.

## 7. Cancelling a running call or a job (round 2)

New tool `cancel` (answered by the reader thread, never waits): it stops the call running now at
its next safe point, or the job `job_id`; `queued: true` also drops the calls waiting behind it
(each answered `cancelled`). Every call runs inside a `deckcraft_engine::task::Task`
(`crates/engine/src/task.rs`): progress and a cancel flag shared with the host. Safe points: between
the slides `deck.build` makes (nothing is added to the session until the whole deck is built),
between the slides a .pptx is read (`deckcraft_pptx::import_with`), between slides of an image export
(the files written so far are named), between PDF pages (`PdfOptions::on_page`), between GIF frames,
between the commands of a `batch`. A cancelled command fails with `cancelled` and the session puts
the presentation back as it was before the command (the engine's rollback of failed commands), so
it is always consistent. A cancelled open job never adds its file; a cancelled export job reports
what it wrote. New error code `cancelled`, job state `cancelled`.
Tests: `tests/mcp-contract/contract.rs` (`a_running_call_stops_at_a_safe_point_when_cancelled`:
cancel answers at once, the call stops long before its end, queued calls dropped, a job cancelled
leaves no document), `crates/engine/src/tests_task.rs` (a cancelled build adds no deck; cancelled
PDF, PNG and GIF exports write nothing; a cancelled read adds no document; PDF progress per page).

## 8. Relationship ids of kept parts (round 2)

- Kept parts are linked **first** in their holder's relationships (the presentation's, each
  slide's), under their original ids, so the writer's own relationships (layout, notes, pictures…)
  take other ids and can never take theirs. Should an original id be taken all the same, the part is
  linked under a new id past every kept one, and every kept XML of that holder that names the old id
  (the slide's or the presentation's extension list) is renumbered with it — relationship-id
  attributes only, all in one pass (no chains). `crates/pptx/src/write/mod.rs` (`link_kept`,
  `renumber_refs`).
- Extension lists that point at kept parts are now kept too (upstream dropped every extension list
  holding a relationship id); one pointing at anything else is still left out.
- A part linked from both the presentation and a slide is written once and linked from both.
- Tests: `kept_id_tests::a_taken_kept_id_is_renumbered_with_the_xml_that_names_it` (pptx unit
  test), `editing_in_place_keeps_media_animations_fonts_and_unknown_parts` (an add-in part on `rId1`
  — an id the writer would give the layout — named by a slide extension, and a part shared by the
  deck and a slide).

## 9. Fonts: the craft-fonts build input (round 2)

Same mechanism as wordcraft: `crates/fonts/build.rs` embeds the faces listed in a craft-fonts
checkout's `fonts/latin-manifest.txt` (presentation fonts) and `fonts/manifest.txt` (scripts) into
the binary, read from `CRAFT_FONTS_DIR` (local builds default to `../craft-fonts` through
`.cargo/config.toml`). With `CRAFT_FONTS_REQUIRED` set the build **fails** (native targets) when:

- `CRAFT_FONTS_DIR` is unset, or the checkout or a listed font file cannot be read;
- no embedded face covers Arabic (`Arab` — Noto Sans Arabic, the fallback every Arabic run without
  a font of its own is drawn with, so every machine draws it the same), Japanese (`Jpan`) or Latin;
- any of Inter (the default face), Carlito, Caladea, Liberation Sans/Serif/Mono (the
  metric-compatible stand-ins for Calibri, Cambria, Arial, Times New Roman, Courier New) has no
  real italic face — italics are then drawn with the font's own italic, not a slanted Regular.

`Hans` is not required (unlike wordcraft): craft-fonts' only Simplified Chinese face is Noto Sans
CJK SC, which DeckCraft's asset policy excludes (AGENTS.md §1, with Source Sans/Serif/Han); Chinese
text uses the Japanese faces' Han glyphs or an installed face.

Release recipe:

```sh
git clone https://github.com/storytold/craft-fonts ../craft-fonts
git -C ../craft-fonts checkout 43913056ce82a3fdad0ef69f6b88d1dc922a8104   # the pin the three craft forks share (whiq-release.yml)
CRAFT_FONTS_DIR="$PWD/../craft-fonts" CRAFT_FONTS_REQUIRED=1 cargo build --release -p deckcraft-cli
```

(Windows PowerShell: `$env:CRAFT_FONTS_DIR="..\craft-fonts"; $env:CRAFT_FONTS_REQUIRED="1"` before
the same `cargo build`.) At that pin the manifests hold Inter Italic, Carlito/Caladea/Liberation
Italic and Bold Italic, Lato/Merriweather/Poppins Italic, the Montserrat/Open Sans/Roboto/Playfair
Display/Nunito Sans italic variable fonts, and Noto Sans Arabic (variable weight).
Test: `craft_fonts_ship_real_italics_and_the_arabic_fallback` (`crates/fonts`): with no installed
fonts, every required family resolves Italic and Bold Italic to a real italic face, Calibri/Arial
italics reach theirs, and an Arabic cluster in an Inter run falls back to the bundled Arabic face.

## 10. Checkpoints against a hard kill; memory as the OS measures it (round 2)

- SIGTERM, end of input, eviction and panics already auto-save (§1). A hard kill — Windows
  `TerminateProcess`, the OOM killer, a power cut — runs nothing on the way out, so unsaved work is
  now also **checkpointed** while the server runs: a background thread (`crates/mcp/src/checkpoint.rs`)
  writes each presentation with unsaved work to `<name>.recovered-checkpoint-<id>.<ext>` (beside
  the other recovered files: the write root) once it has `--checkpoint-edits` (default 10) edits
  not in the checkpoint yet, or once the oldest of them is `--checkpoint-secs` (default 30) old;
  `0` turns either trigger off. It works from the worker's snapshot of the last finished call, so
  a long call never delays it and the worker never waits for it.
- The checkpoint is replaced in place (temporary file, then rename: never a half-written file, no
  pile of copies). It is removed once superseded — the presentation saved to its file, or a full
  recovered copy written on close, eviction, SIGTERM or the end of input — and kept, and named in
  the next answer, if the presentation goes away with work no other file holds. After a hard kill
  the next run lists it in `recovered_files` with the other recovered files; it opens as a
  presentation. `server_status.checkpoints` shows the triggers and the current checkpoint files.
- Memory: `server_status.memory` (and the `--max-memory-mb` eviction) uses the process's resident
  memory as the OS reports it, not an estimate: the working set from `GetProcessMemoryInfo` on
  Windows, `resident_size` from `task_info(MACH_TASK_BASIC_INFO)` on macOS, `Rss` from
  `/proc/self/smaps` on Linux (crate `memory-stats`), plus the committed size (Windows
  `PagefileUsage`, macOS/Linux virtual size), with `measured` and the `source` named. The crate
  type-checks for `x86_64-pc-windows-gnu` here (`cargo check --target x86_64-pc-windows-gnu -p
  deckcraft-cli`); it was not run on Windows or macOS in this container.
- Tests (`tests/mcp-contract/contract.rs`): `a_hard_kill_loses_little_thanks_to_checkpoints` (3
  edits → checkpoint, not before; more edits replace it in place; SIGKILL; the next run names it and
  it opens with every checkpointed slide; `memory.rss_bytes` is measured),
  `checkpoints_follow_time_and_go_once_the_work_is_saved` (the time trigger; a save removes the
  checkpoint; closing writes the recovered copy and removes the new one).

## 11. Progress on every job (round 2)

Every job — and every running call, in `server_status.current_call` — reports `progress` (0..1,
never going back, 1 only once done), the `stage` it is in, that stage's `steps` (`done`/`total`)
and the `stages` passed so far. Work in several stages names each with the share of the whole it
covers (`deckcraft_engine::task::phase`), so progress runs evenly across them:

| job | stages (share of the whole) and what is counted |
|-----|------------------------------------------------|
| open `.pptx`/`.potx` | reading the file (0–15 %, bytes, 4 MB chunks with a safe point each) → reading the presentation / reading slides (15–90 %, slides) → adding it to the session (90–100 %, when the worker takes it in) |
| open `.deckcraft`, outline | reading the file (bytes) → reading the presentation → adding it to the session |
| export PDF | writing PDF pages (0–90 %, pages, vector or raster) → writing the file (90–100 %, bytes) |
| export PNG/JPEG (all slides) | rendering slides (0–100 %, slides; each file written as its slide is done) |
| export GIF | rendering GIF frames (0–90 %, frames) → writing the file |
| export / save `.pptx`/`.potx`/`.ppsx` | writing slides (0–50 %, slides) → compressing the package (50–90 %, bytes of parts) → writing the file |
| export / save `.deckcraft`, outline | writing the presentation → writing the file |
| `batch` (a call) | running commands (commands) |
| `build_deck` (a call) | slides built |

Every count is also a safe point for `cancel` (§7), except the final file write (the file is
written whole or not at all). Code: `crates/engine/src/task.rs` (`phase`, `Task::overall`,
`Task::stages`), `crates/engine/src/cmd/file.rs`, `crates/engine/src/io.rs`
(`read_file_reporting`, `write_file_reporting`), `crates/pptx/src/write/mod.rs` (`export_with`),
`crates/pptx/src/opc.rs` (`finish_with`), `crates/mcp/src/jobs.rs`. Tests:
`tests_task::every_job_reports_its_stages_and_progress` (engine: every export format, save, and
opening `.pptx` and `.deckcraft`), `task::tests::phases_map_their_steps_into_the_whole_and_never_go_back`,
and `long_work_runs_as_a_job` (contract: PDF, PNG, `.pptx` export jobs and an open job report
their stages; the open job is seen in "reading the file" while it runs).

## Parity pass (2026-10-18): one contract surface for the three craft forks

WordCraft, GridCraft and DeckCraft were built independently against the same contract; this pass
read the three MCP servers side by side and gave them one shared surface. **`CONTRACT-PARITY.md`**
(the same file in the three repositories) is the table: every contract item, what each app did
before, and the one shape all three answer with now. Where an earlier section of this file says
otherwise (an error code, a field name, a flag, a default), the parity pass and
`CONTRACT-PARITY.md` are what holds. Domain tools keep their names.

| Change | Ported from | Where | Tested by (`tests/mcp-contract/contract.rs` unless noted) |
|---|---|---|---|
| Error codes from the shared set of 18 (`contract::code::ALL`): `forbidden` → `outside_root` (with both roots), and `locked`, `disk_full`, `password_required`, `wrong_password`, `not_available`, `invalid_request` classified; `candidates` → `closest`; JSON-RPC errors carry `{code, reason, next_step}` in `data`; arguments that are not an object answer `invalid_argument` (were ignored) | WC, GC | `crates/mcp/src/contract.rs`, `server.rs`, `runtime.rs` | every answer: `common::Mcp::check` checks the code is in the shared list; `errors_have_a_code_a_reason_and_a_next_step` |
| A call still running after `--job-after-ms` (15000), or sent with `async: true` (any tool), or one the client gave up on (`notifications/cancelled`), carries on as a job: its caller gets `{job_id, status: "running"}` and the answer (pictures included) waits in `job_status` — a client timeout no longer loses a long `build_deck` or `batch` | WC, GC | `runtime.rs` (`hand_off`, worker, watchdog), `state.rs` (`current_request`, `new_job_for`, `job_answered`) | `a_long_call_becomes_a_job_whose_result_survives` |
| `job_status` in the shared shape: `status` (was `state`), `tool` (with the old `kind`'s meaning), `progress`, `stage`, `steps`, `stages`, `result` or `error` (a cancelled job's error too); `list_jobs` and `job_status {}` answer `{jobs}` (was a bare array) | WC, GC | `state.rs` (`Job::to_value`), `runtime.rs` | `long_work_runs_as_a_job` |
| `cancel` answers `{cancelled, status: cancelling\|not_running\|…, job_id, tool, next_step}`; a cancelled `batch` puts the presentation back as it was before the call (the commands before the stop no longer stay) | WC, GC (rollback) | `runtime.rs`, `tools.rs` (`batch`) | `a_running_call_stops_at_a_safe_point_when_cancelled` (a 30 000-command batch cancelled: one slide left) |
| Progress notifications: a request with `_meta.progressToken` gets `notifications/progress` while it runs | WC | `runtime.rs` (`progress_notification`) | `a_call_with_a_progress_token_gets_progress_notifications` |
| Checkpoints write the recovered file itself, `<name>.recovered-<YYYYMMDD-HHMMSS>.<ext>` (was a separate `<name>.recovered-checkpoint-<id>.<ext>`); an auto-save of the same stretch of work (close, eviction, SIGTERM, end of input) brings that file up to date instead of writing a second one; `server_status.checkpoints` gains `pending_edits` and `writes`; the start-up scan skips a crash's `.saving` file | WC, GC | `checkpoint.rs` (`file_name`, `take_path`, `status`), `autosave.rs` (`write_recovered`, `free_name`, `scan`) | `a_hard_kill_loses_little_thanks_to_checkpoints`, `checkpoints_follow_time_and_go_once_the_work_is_saved` |
| `server_status` in the shared shape: `documents` with `name`, `current_call` with `job_id` and the progress fields, `memory {rss_bytes, committed_bytes, limit_bytes, measured, source}` (was `rss_mb`, `limit_mb`), `fonts {source, faces, families, default, arabic}`, `evicted [{name, reason, recovered_path, original_path}]`, `recovered_files [{path, reason, original, at}]`, `limits.job_after_ms`; errors and answers use `recovered_path` / `original_path` (were `recovered`, `reopen`) | WC, GC | `server.rs` (`status_value`, `fonts_value`), `state.rs` | `server_status_has_the_shared_shape`, `eviction_auto_saves_and_the_next_call_names_the_file` |
| Defaults: `--busy-after-ms` 300 (was 8000: a waiting call answered `busy` only after 8 s), `--open-job-mb` 20 (was 24; decimals accepted), checkpoints every 20 edits / 60 s (were 10 / 30); `--max-memory-mb` no longer floors at 16 | WC, GC | `state.rs` (`Config`), `apps/deckcraft-cli/src/main.rs`, `help.rs` | the suite passes the flags it needs |
| Every tool takes `async`, `continue_from` (on list tools read as `offset`) and `max_bytes`; enum values in any case; a list given as `"a, b"` | WC, GC | `tools.rs` (`tool`), `contract.rs` (`coerce`, `COMMON_ARGS`), `server.rs` (`finish`) | `oversized_results_are_trimmed_and_continue`, `contract::tests` |
| OLD_ renames also say so in `warnings` | WC, GC | `server.rs` (`finish`) | `saves_keep_the_previous_file_as_old` |
| `roundtrip_check`: open + save a deck in memory and report what a save would drop — parts, relationships, content types, binary parts, each XML part's element inventory — with WordCraft's report keys | WC | `crates/mcp/src/roundtrip.rs` (new, the same as GridCraft's), `server.rs`, `tools.rs` | `roundtrip_check_reports_what_a_save_would_keep`, `roundtrip::tests`, `smoke.py` |
| Annotations: `evict` idempotent; `roundtrip_check` read-only | — | `tools.rs` (`hints`) | `annotations_tell_reads_from_writes` |
| The contract suite takes `DECKCRAFT_CLI` (another binary to test), as WordCraft's and GridCraft's take theirs | WC, GC | `tests/mcp-contract/common/mod.rs` | the release workflow |
| `whiq-release.yml` and `engines.lock.example` (below) | — | `.github/workflows/whiq-release.yml`, `engines.lock.example` | the workflow runs the contract suite and `smoke.py` on the built binary |

### Fonts: one craft-fonts pin for the three forks

DeckCraft already pinned craft-fonts **`43913056ce82a3fdad0ef69f6b88d1dc922a8104`** (§9); WordCraft
and GridCraft pin it now too, and `whiq-release.yml` checks it out.

### Release workflow

Hardened (2026-10-20, as GridCraft's 13025be and the P6 clone's de992a2): a published asset is never
replaced (no `--clobber`: a re-run on a tag whose release already has files fails clearly; a release
made empty on the Releases page still gets its files); a `plan` job resolves the ref (a dispatch
naming a tag that already exists builds that tag, a new tag the dispatched commit), every checkout
uses it, and the release `--target` and `BUILD.txt` name `git rev-parse HEAD`; the archives are
reproducible (tar sorted, the commit's mtime, owners 0/0, `gzip -n`; the Windows zip written by an
inline Python `zipfile` with sorted entries and fixed dates and modes).

`.github/workflows/whiq-release.yml` (new; the upstream `release.yml` is untouched): on a tag
`whiq-v*` (or Run workflow, with an optional tag to publish) it builds only `deckcraft-cli`, for
`x86_64-unknown-linux-musl` (static: the host's glibc does not matter) on ubuntu-22.04 and
`x86_64-pc-windows-msvc` (static C runtime) on windows-2022, with craft-fonts checked out at the
pin and `CRAFT_FONTS_REQUIRED=1`; runs the contract suite (`mcp_contract`, `mcp_deck`) against the built binary on both (`DECKCRAFT_CLI`), and
`smoke.py` (on Windows too) plus a "statically linked" check on Linux; and publishes a GitHub release with
`deckcraft-cli-<tag>-linux-x86_64.tar.gz`, `deckcraft-cli-<tag>-windows-x86_64.zip` (binary, licences,
the embedded fonts' licences, `CONTRACT-PARITY.md`, `WHIQ-CHANGES.md`, `BUILD.txt`), `SHA256SUMS`
and `engines.lock`. Actions are pinned by commit (checkout, rust-toolchain, rust-cache, as in
upstream CI) or by major (upload/download-artifact); no signing; no secrets (the job's own
`GITHUB_TOKEN` publishes). `engines.lock.example` at the root shows the JSON the platform's build
script reads: a list of `{app, tag, file, sha256}`, one per archive; the release's `engines.lock`
is that file with the real hashes.


### Test status after the parity pass (Linux x86_64, 2026-10-18, craft-fonts 43913056, `CRAFT_FONTS_REQUIRED=1`)

- `cargo build --release -p deckcraft-cli` succeeds; against the release binary
  (`DECKCRAFT_CLI=target/release/deckcraft-cli cargo test --release -p deckcraft-cli`): `mcp_contract`
  21/21 (17 before, plus the call-job, `roundtrip_check`, `server_status` shape and progress
  notification tests), `mcp_deck` 7/7, and the CLI's other tests; `smoke.py` passes on it.
- `deckcraft-mcp` and `deckcraft-engine`: 358 tests pass, 0 fail, 1 ignored; with the CLI, 410 pass.
  `cargo clippy --no-deps -D warnings` on `deckcraft-mcp` / `deckcraft-cli` passes. (A plain
  `cargo clippy` stops at an upstream lint in `crates/model/src/trendline.rs:468`, "manual
  `!Range::contains`", which Rust 1.97's clippy reports and the parity pass did not touch.)
- musl: `cargo build --release --locked -p deckcraft-cli --target x86_64-unknown-linux-musl` gives a
  `static-pie linked` binary; `mcp_contract` (21/21), `mcp_deck` (7/7) and `smoke.py` pass on it.

## Platform pass (2026-10-20): OLD_ off, structured errors everywhere, file arguments

| Change | Where | Tested by (`tests/mcp-contract/contract.rs`) |
|---|---|---|
| `--automation-no-old-copies`: saves, exports and `build_deck` replace files, with no `OLD_` copy and no `previous_files_renamed` (the platform keeps the backups, and no longer needs to pass `overwrite: true` on every call); `server_status.limits.old_copies` says which. Without the flag nothing changes. | `apps/deckcraft-cli/src/main.rs`, `help.rs`, `crates/mcp/src/state.rs` (`Config::keep_old`), `server.rs` | `old_copies_can_be_turned_off_for_a_supervisor` |
| A line that is not JSON was answered with a bare `parse error` message; it now carries `{code, reason, next_step}` in `error.data` like every protocol error. A batch's failed steps (`results[].error`, stopped or with `keepGoing`) were the engine's message as a string; they are now the error object. | `crates/mcp/src/runtime.rs`, `server.rs` (`structured_steps`) | `errors_have_a_code_a_reason_and_a_next_step` |
| `tools/list` names the files a tool reads: `_meta: {"whiq/files": {"read": [argument names], "opens": bool}}` on `open_presentation` (`path`, opens), `new_presentation` (opens), `build_deck` (`template`, opens; its `path` is the output), `adopt_template`, `roundtrip_check` and `insert_picture` (`path`). The same key in every craft app (CONTRACT-PARITY.md). | `crates/mcp/src/tools.rs` (`files_meta`) | `annotations_tell_reads_from_writes` |

Also: a `collapsible_if` that Rust 1.97's clippy reports in the contract client (`plain_path`) is collapsed.

Test status (Linux x86_64, craft-fonts 43913056): `cargo test --workspace --exclude deckcraft
--no-fail-fast` (the desktop app needs ALSA headers this container lacks): every test passes but the
same 12 `deckcraft-ui-egui` ones that need a GPU ("No adapter found"); `long_work_runs_as_a_job` is
timing-sensitive under a loaded machine (failed once, passed on the next runs). `cargo clippy
--no-deps -p deckcraft-mcp -p deckcraft-cli --all-targets -- -D warnings`, `cargo fmt --check`,
`cargo xtask layers`, `assets` and `wasm` pass (a workspace clippy still stops at the upstream lint in
`crates/model/src/trendline.rs:468`, below). `cargo build --release --locked -p deckcraft-cli`
(`CRAFT_FONTS_REQUIRED=1`) succeeds; against that binary `mcp_contract` passes 22/22, `mcp_deck`
7/7, and `smoke.py` passes.

## Stable document handles, `logo` read, a release that publishes whole (2026-10-20, whiq-v0.7.2)

| Change | Where | Tested by (`tests/mcp-contract/contract.rs`) |
|---|---|---|
| A presentation is named by `document: "doc-<uid>"`, which stays the same while it is open (the window index shifted when another one closed). `open_presentation`, `new_presentation`, `build_deck` and an `open` job's result answer with it; the window index stays as `index`. Every presentation tool takes `document` (the handle, or the uid) and acts on that presentation; the presentation active before comes back after the call. `server_status.documents[].document`. `close_presentation {document?, discard?}` refuses unsaved changes (`failed`) unless `discard: true`, instead of auto-saving them, and the other presentations stay as they are. An unknown handle is `not_found` with `open_documents` and `closest`; with `--connect` a handle is `not_available`. Every dirty presentation was already recovered on SIGTERM, end of input and eviction. | `crates/mcp/src/server.rs` (`handle_of`, `select_handle`, `OPENS_DOCUMENT`, `close_active`, `adopt_pending`), `tools.rs` | `document_handles_keep_an_export_apart_from_the_open_presentation` |
| `build_deck` reads `logo` (an image) as well as `template`: `_meta["whiq/files"].read` is `["template", "logo"]`. The read lists were checked against every tool's schema; images named inside `slides[]` (`image`, `images`) are not listed (they are not top-level arguments). | `tools.rs` (`files_meta`) | `annotations_tell_reads_from_writes` |
| `whiq-release.yml` publish: draft first, each file uploaded on its own and checked after any failed upload, published once all are there (see WordCraft's WHIQ-CHANGES.md: its whiq-v0.7.1 run hit gh's retry of an upload that had arrived). | `.github/workflows/whiq-release.yml` | the upload function run against a stubbed `gh` |

## File-size pass (2026-10-21): nothing limited by file size, nothing dropped in silence

The owner's rule: no tool is limited by file size. Large files work by streaming; what has to sit
in memory is bounded by the machine's memory (the `--max-memory-mb` the platform passes, from
which every in-memory limit is a share), and a limit that is reached is reported, never a silent
cut. Measured over MCP stdio with the audit's driver (`--max-memory-mb 400`, RSS of the process):

| Case | Before (whiq-v0.7.2) | After |
|---|---|---|
| 20 slides + 600 MB video: open | 617 MB, `damagedMedia: []` | 27 MB |
| … save | **646,768 bytes: the video and its shape gone** | 629,792,692 bytes, the video byte for byte (29 MB) |
| … `roundtrip_check` | 1,252 MB, `lossless: false, missing part ppt/media/video1.mp4` | 29 MB, `lossless: true` |
| 50 slides + 200 MB video: open / save / `roundtrip_check` | 617 / 650 / 1,081 MB | 27 / 29 / 15 MB |
| 400 slides, 400 pictures + a 200 MB orphan part: open | 887 MB, the orphan dropped on save in silence | 174 MB, `unreferencedParts` names it; the save answers `unreferencedPartsDropped` |
| … export PDF, then the next call | evicted (the watchdog closed it while the export job ran) | not evicted (no eviction while a call or job runs) |

| Change | Where | Tested by |
|---|---|---|
| **Media kept on disk.** Video, sound and 3-D parts from 8 MiB, and pictures from 64 MiB, are inflated straight from the zip into a spill file (a folder `pid-<pid>` of its own under `deckcraft/spill` in the user's data folder, not the temporary one that cleaners empty; `DECKCRAFT_SPILL_DIR` moves the base) and stream from there into every save, export, auto-save and checkpoint (`MediaItem::spill`; `has_bytes`, `byte_len`, `bytes`, `shared_bytes`, `same_bytes`). A spill file goes with the last item holding it and stays open while its part is cold (a cleaner deleting it does not take the part); a part that cannot be read back is an error (`try_bytes`, `try_shared_bytes`; `media.info`, `media.posterFrame`, `build_deck` sizing) or noted (`Presentation::media_failure`, which `file.render`, image exports and `review.revisions` check), never empty bytes. A process holds a lock on its folder for its life; start-up removes the folders of killed processes (their lock is free), never a live process's whatever its age. `MAX_PART` (512 MB, the skip-and-`log::warn!` that dropped the 600 MB video) is gone. | `crates/model/src/spill.rs`, `lib.rs`; `crates/pptx/src/opc.rs` (`Package::media`), `read/mod.rs` (`media_for`), `write/mod.rs` (`PartData::Disk`) | `spill.rs` tests; `pptx` `whiq_size_tests::a_large_video_streams_through_a_spill_file_and_is_saved_whole`; `format` `whiq_large_media_round_trips_through_a_spill_file` |
| **The package is read lazily from the file**, never whole: `Package::open_reader` over the open file; a part is inflated when the importer asks for it; the in-memory limits (`Limits::from_budget`: a part a quarter of the budget, all parts twice it, entries one per KB, never below the old values) are shares of the memory budget. | `opc.rs`, `read/mod.rs` (`import_reader`), `engine/src/cmd/file.rs` (`read_presentation_file`), `engine/src/io.rs` (`open_file`) | as above |
| **Nothing skipped in silence.** Every part the reader cannot keep (a limit reached, an unreadable entry, malformed XML, an oversized embedded font, a zip bomb past 1,000:1 and 256 MB) is in `ImportReport::not_kept`, which the open answer lists in `damagedMedia`, and the file then opens as a repaired copy (a save never overwrites the original without the part). Parts no relationship points at are `unreferencedParts` (PowerPoint drops them too); the save that drops them says `unreferencedPartsDropped`. `roundtrip_check` adds `notKept` and `unreferencedParts`. | `opc.rs` (`not_kept`, `unused_parts`), `cmd/file.rs` (`adopt_loaded`, `save`) | `pptx` `whiq_size_tests::a_part_past_the_memory_limit_is_reported_not_skipped_in_silence`, `parts_nothing_refers_to_are_listed` |
| **Saves stream into the file**: `.pptx` / `.potx` / `.ppsx` and `.deckcraft` are written straight into the temporary sibling (`io::write_file_streamed`: the same root check, atomic rename, `OLD_` policy); the model's bytes are shared with the writer, not copied. `export_into`, `format::save_into`, `cmd::file::save_to_path`. | `opc.rs` (`PackageOut::finish_into`), `write/mod.rs` (`export_into`), `format/src/lib.rs`, `engine/src/io.rs`, `cmd/file.rs`, `mcp/src/jobs.rs`, `autosave.rs`, `checkpoint.rs` | the measurements above; every save test |
| **`roundtrip_check` compares binary parts by their zip CRC-32 and size** (never inflated) and saves to a scratch file in the spill folder; XML parts are compared within a share of the budget. | `mcp/src/roundtrip.rs` (`compare_readers`), `server.rs` | `roundtrip.rs` tests |
| **Memory pressure never interrupts a write, and never costs a save.** The watchdog closes presentations only when no call and no job runs (an export job used to be evicted under), sheds the decoded-picture caches first (`deckcraft_render::release_caches`), and gives a reason with both numbers. A `save_presentation` (or `export` / `file.save` in the same format) of a presentation the server closed writes its auto-saved copy (or its unchanged original) where it was asked, byte for byte, without opening it (`saved_from`, `evicted`, `next_step`). | `mcp/src/runtime.rs` (watchdog), `server.rs` (`save_evicted`) | `contract.rs` `a_save_after_a_memory_eviction_writes_the_auto_saved_work` |
| Native `.deckcraft`: media from the spill thresholds go to spill files on load; `MAX_ENTRY` / `MAX_TOTAL_MEDIA` apply only to what is held in memory and are shares of the budget (at least 2 GB / 4 GB); messages give the numbers. | `format/src/lib.rs` | `whiq_large_media_round_trips_through_a_spill_file`, the budget tests |
| GIF export streams into the file a frame at a time (one frame in memory, no frame or size cap; a `slides` list longer than 100,000 is refused as hostile). A GIF built in memory (`file.saveBytes`) is capped at half the budget (at least 200 M pixels) and the refusal names the file route. Photo albums: what one call adds is a share of the budget (a quarter, one picture an eighth, at least 64 MB / 32 MB; items follow), each refusal saying to insert the rest with another call. | `engine/src/gif_export.rs` (`encode_into`), `cmd/file.rs` (`gif_to_path`), `cmd/insert.rs` | `gif_export` tests |
| `--max-memory-mb` sets the readers' budget (`spill::set_memory_budget`); without it, half the machine's memory (Linux) or 4 GB. | `apps/deckcraft-cli/src/main.rs` | `spill.rs` `the_budget_follows_the_host` |

## Engine-drawn preview, reading markdown, bulk batches (2026-10-30, whiq-v0.7.4)

The owner's decision (third ledger, item 13): the platform's Preview tab is drawn by the engines, not
by the platform's own renderers, and not as pictures. DeckCraft now draws the preview page the
platform's `shared/render/pptx.ts` (+ `pptxShapes.ts`) made, from its own model and renderer, and
reads a deck as markdown for the platform's `read_document`. The platform calls `render_preview`
itself when a file is created or opened.

| Change | Where | Tested by |
|---|---|---|
| **`render_preview`** (new tool; command `file.renderPreview`; CLI `deckcraft-cli preview`): one self-contained HTML page (no fetch, no script; the same kind of page `renderPptxHtml` returned: a heading, one card per slide in order with `n/N`, speaker notes in a `<details>`, light and dark styles), each slide **vector SVG drawn by the renderer itself**: it records the slide on the `Recorder` (the display list the vector PDF uses) and writes the operations as SVG: paths with their fills, outlines, dashes, caps and joins; linear and radial gradients as paint servers; clips; opacity groups; blur filters (shadows, glow, soft edges) as `feGaussianBlur`; the Porter-Duff layers of the effects (a shadow recoloured in the shape's silhouette, a soft edge, a fade) as masks; blend modes as `mix-blend-mode`. So the layout and master background, preset geometries, lines, connectors with their arrowheads, freeforms, tables, native charts, slide-number fields and pictures come out as the app draws them. Text is the shaped glyphs of the embedded fonts (Arabic and every script look as in the app, RTL included), each glyph outline written once per page and drawn with `<use>`, with the characters kept as invisible `<text>` over them for search and copy. Pictures are data URIs, written once per page: the picture's own bytes when a browser shows them as stored (PNG, GIF, WebP, JPEG without an EXIF rotation, each up to 3 MiB and 24 MiB a page), else its pixels at the size drawn (JPEG or PNG). Nothing is painted to pixels. Any size of deck: `slide_start` (0-based) / `slide_count`; returned in `html`, a page stops before the slide that would pass the answer budget (`max_bytes`, default `--max-result-bytes`) and `next_slide_start` says where to go on (never trimmed; a single slide over the budget is retried with its pictures smaller, then `too_large` naming `out`); with `out` the page goes to an .html file whole. Reads `path` (a file, not opened, kept for the next window while unchanged; released under memory pressure) or the open presentation. | `crates/render/src/svg.rs` (new), `images.rs` (`source_of`), `crates/engine/src/preview.rs` (new), `cmd/preview.rs` (new), `crates/mcp/src/tools.rs`, `server.rs`, `runtime.rs`, `apps/deckcraft-cli/src/main.rs`, `help.rs` | `engine` `preview::tests` (the page's shape, shapes / connectors / arrows / freeforms, a chart, a table, a picture embedded once as its own bytes, notes, Arabic shaped and right to left, a 100-slide deck in windows and by budget, gradients and shadows as vectors); `svg::tests`; `mcp_deck` `render_preview_and_export_markdown_read_a_fifty_slide_deck_in_windows`; `mcp_contract` `annotations_tell_reads_from_writes` |
| **`export_markdown`** (new tool; command `file.exportMarkdown`; CLI `deckcraft-cli markdown`): the deck as markdown for an agent: `## Slide N: title` (hidden marked), text with bullet levels and numbering as the slide shows them (the master's list styles resolved), **bold** / *italic*, tables as markdown tables (merged cells empty, `|` escaped), chart data as a categories × series table (scatter: x), pictures' descriptions, SmartArt nodes, speaker notes as a quote; footer, date and slide-number placeholders left out. Windows as `render_preview` (`slide_start`, `slide_count`, the budget, `next_slide_start`, `out` for an .md file). `inspect_document` lists slides but not their content and `export` `outline` drops tables' structure, charts and notes, so neither fitted. | same files | the same tests |
| **`batch` takes the editing tools**: an item is `{command, params}` as before or `{tool, args}` with `add_slide`, `go_to_slide`, `add_shape`, `add_text_box`, `set_text`, `insert_picture`, `insert_table`, `insert_chart`, `add_overlays`, `select`, `run_command` (names forgiving; an unknown one is `not_found` with `closest` before anything runs); `slide` on an item makes that slide current first. A trimmed batch answer no longer tells the caller to call the batch again with `continue_from` (which ran every edit a second time): it says the commands all ran. Measured: one `build_deck` call builds 50 slides (charts, tables, pictures, Arabic); one `batch` of 212 items (10 slides, 150 shapes, 30 `set_text`, 10 tables, 10 commands, a picture with overlays) runs in one call. Nothing else limited large batches (`deck.build` takes 2000 slides a call; a long call becomes a job). | `crates/mcp/src/tools.rs` (`BATCH_TOOLS`, `batch_tool`), `server.rs` | `mcp_deck` `one_batch_applies_hundreds_of_edits`, `render_preview_and_export_markdown_read_a_fifty_slide_deck_in_windows` |
| **A deck worked like a person in PowerPoint** (owner, 2026-10-30): new tools `find_text`, `replace_text`, `delete_shapes`, `delete_slides`, `set_notes`, `set_bounds`, `format_shape`, `edit_chart` (each a few existing commands, `slide` to act on another slide; all but `find_text` also batch items); `inspect_document` lists every slide master with its layouts (`masters`); `inspect_slide` gives a picture's file (`picture: {media, name, type, bytes}`). The coverage table below is tested row by row on a real .pptx. | `crates/mcp/src/tools.rs` (`edit_tool`), `crates/engine/src/cmd/inspect.rs` | `mcp_deck` `an_agent_reads_creates_edits_deletes_and_searches_a_real_deck` |

Coverage: what an agent can do with a deck through MCP, all in
`mcp_deck::an_agent_reads_creates_edits_deletes_and_searches_a_real_deck` (a `build_deck` .pptx saved,
reopened, worked, saved and reopened) unless another test is named.

| Capability | Tool (command) | Checked |
|---|---|---|
| Read the slides in order, their layouts; the masters and their layouts | `inspect_document` (`slides`, `layouts`, `masters`) | titles in order; masters' layouts |
| Read every shape's text, placeholders, boxes, fills; groups and their children | `inspect_slide` (`shapes[].text`, `children`) | bullets' text; a group's two children |
| Read a table's cells | `inspect_slide` (`table.cells`), `export_markdown` | cells; markdown table |
| Read a chart and its data | `inspect_slide` (`chart.categories`, `series`), `export_markdown` | categories and values |
| Read pictures | `inspect_slide` (`picture`), `export_markdown` (`*[Picture: …]*`) | `image/png` |
| Read speaker notes | `inspect_slide` (`notes`), `inspect_document`, `export_markdown` | notes text |
| Read the whole deck for an agent, any size | `export_markdown` (windows) | also `render_preview_and_export_markdown_read_a_fifty_slide_deck_in_windows` |
| Look at a slide | `render_slide` (PNG), `render_preview` (vector page) | an image block; 5 cards |
| Create a slide from a layout | `add_slide`, `build_deck` | `titleOnly` slide |
| Create shapes, lines, connectors (with arrows) | `add_shape`, `run_command shape.connect`, `format_shape {tail}` | ids read back; arrowhead and dash |
| Create text boxes, tables, charts, pictures | `add_text_box`, `insert_table`, `insert_chart`, `insert_picture` | ids read back |
| Create notes | `set_notes` | notes found by `find_text` |
| Group / ungroup | `run_command arrange.group` / `arrange.ungroup` | children read back |
| Edit text (shapes, table cells) | `set_text`, `text.set {cell}` | edited text, cell `99` |
| Edit position, size, rotation | `set_bounds` | box `[50, 130, 140, 70]` |
| Edit style: fill, outline, dash, arrowheads, text bold / size / colour / alignment | `format_shape` | fill `#00B050`; bold, size 20 in the shape |
| Edit a chart's type, data, title | `edit_chart` | categories, title, bar type |
| Edit a table's structure | `run_command table.insertRowBelow` (and the other `table.*`) | 3 rows |
| Change a slide's layout | `run_command slide.layout` | `Two Content` |
| Many edits in one call | `batch` (`{tool, args}` / `{command, params}`, `slide`), `build_deck` | the edits above in one batch; `one_batch_applies_hundreds_of_edits` (212 items) |
| Delete shapes, tables, charts, pictures, lines | `delete_shapes` | gone from `inspect_slide` |
| Delete notes | `set_notes {text: ""}` | empty notes |
| Delete slides | `delete_slides` | titles after |
| Find text across slides → slide + shape (+ cell, notes) | `find_text` | slides 1 and 2 with shape ids; a notes match with no shape |
| Find and replace | `replace_text` | replaced count = found count |
| Save and reopen with the edits | `save_presentation`, `open_presentation` | markdown of the reopened file |

Tool schemas (every tool also takes `caller`, `async`, `continue_from`, `max_bytes`, `document`):

- `render_preview {path?, slide_start?, slide_count?, out?, notes?}` → `{format: "html", html | out, bytes, slide_count, slide_size: {width_pt, height_pt, width_in, height_in, width_emu, height_emu}, slide_start, slides_rendered, next_slide_start (null at the end), complete, slides: [{index, number, title, hidden, notes}], pictures: {embedded, original, reencoded, bytes}, source?, next_step?, warnings?}`. `_meta["whiq/files"] = {read: ["path"], opens: false}`; not read-only (it may write `out`), not destructive, idempotent.
- `export_markdown {path?, slide_start?, slide_count?, out?}` → `{format: "markdown", markdown | out, bytes, slide_count, slide_size, slide_start, slides_exported, next_slide_start, complete, source?, next_step?, warnings?}`; the same `_meta` and hints.
- `batch {commands: [{command?, params?, tool?, args?, slide?}], keepGoing?}` (was `[{command, params}]`).
- `find_text {text, matchCase?, wholeWords?}` → `{count, matches: [{slide, shape (null: notes), cell?, para, start, end, name, p}], paragraphs}` (read-only; each paragraph a match is in is listed once, `p` is its index — item 26).
- `replace_text {text, with, matchCase?, wholeWords?}` → `{replaced}`.
- `delete_shapes {ids, slide?}` → `{deleted}`; `delete_slides {indices}` → `{deleted}`; `set_notes {text, slide?}`.
- `set_bounds {id, x?, y?, w?, h?, rot?, slide?}` → `{id}`; `format_shape {id, fill?, line?, lineWidth?, dash?, head?, tail?, bold?, italic?, size?, color?, align?, slide?}` → `{id}`; `edit_chart {id, type?, categories?, series?, title?, slide?}` → `{id}`.

Test status (Linux x86_64, craft-fonts 4391305, 2026-10-30): `cargo test -p deckcraft-render -p
deckcraft-engine -p deckcraft-mcp -p deckcraft-cli`: render 175, engine 335 (+1 ignored), mcp 24 + 6,
CLI 12 + 8 + 2, `mcp_contract` 25/25, `mcp_deck` 12/12 (3 new), `mcp_roots` 2 pass. Under the loaded
build machine one timing test failed per full run, a different one each time
(`long_work_runs_as_a_job`, `a_running_call_stops_at_a_safe_point_when_cancelled`,
`recovery::tests::another_running_instance_keeps_its_entries`); each passes on its own and on the next
run. `smoke.py` passes on the debug binary; `cargo clippy --no-deps -D warnings` on the four crates with
`--all-targets`, `cargo fmt --check`, and `cargo check --target wasm32-unknown-unknown -p
deckcraft-engine` pass. The preview was compared by eye with `render` PNGs in a headless Chromium (the
sample deck; a slide with shadows, glow, a gradient, a bent connector with an arrowhead, a freeform, an
Arabic title and table, a picture): the same drawing.

Not done here: the platform side (calling `render_preview` on create / open, and `read_document` through
`export_markdown`) is the platform's change. SVG has no conic gradient, so a sweep gradient is drawn as a
radial one between its first and middle colours; a tiled picture mirrored on alternate tiles repeats
unmirrored; masks (`mask-type: alpha`) need a current browser.

## A customer's file keeps what the edit did not touch (2026-10-31, whiq-v0.7.5)

The owner's rule: editing a customer's file must not lose anything it holds. The platform's edit-in-place
check (a python-pptx deck: `selfchecks/shared/craftEditInPlace.selfcheck.ts`) found a save of an edited
deck dropping the thumbnail, the document properties (title, creator, subject, keywords, company,
manager), one placeholder per notes page and some layout paragraph properties. On that deck
`roundtrip_check` also listed masters' and layouts' extension lists (`p14:creationId`), the theme's
system colours, presentation and master default paragraph properties, presentation-property extensions
and the notes view properties. The writer rebuilds every part from the model, so whatever the model does
not hold was lost even from parts the edit never touched.

| Change | Where | Tested by |
|---|---|---|
| **The reader records the package it read** (`Presentation::source`, never saved in `.deckcraft` files, never part of comparing presentations): the part each master, theme, layout, slide, chart and notes page came from, the original bytes of those parts and of their relationships, of the presentation part and of the presentation, view and table-style properties (at most 256 MB a package), `docProps/core.xml`, `docProps/app.xml`, the thumbnail, every entry's CRC-32 and size (from the zip directory), and a copy of the model as read (after the engine's repair pass, which is not an edit). | `crates/model/src/source.rs` (new), `lib.rs`, `chart.rs` (`ChartKept::part`); `crates/pptx/src/read/source.rs` (new), `read/mod.rs`, `read/chart.rs`, `opc.rs` (entry CRCs); `crates/engine/src/cmd/file.rs` | below |
| **Parts keep their names** on save: masters, themes, layouts, slides, notes pages, the notes and handout masters, an unchanged chart and its workbook and style parts; new objects get names no original part has. (Notes pages were renumbered by slide, the chart's workbook became `keptN.xlsx`.) | `crates/pptx/src/write/keep.rs` (`Namer`, new), `write/mod.rs`, `write/chart.rs` | `keep::tests::fresh_names_never_take_a_kept_one` |
| **A part the edit did not change is written as it was, byte for byte, with its relationships**: when the writer's output for the part now equals its output for the model as read, and every part its original relationships point at is in the save as the same object (a part that keeps its name) or with the same bytes (CRC-32 and size). Everything else is written from the model as before. Editing one text box now changes only that slide (and its relationships), the document properties and the package's content-type and root relationship lists. | `write/keep.rs` (`pass_through`), `write/mod.rs` (`build_package` writes the package twice when the presentation came from a file: now and as read) | `mcp_deck` `editing_a_customer_deck_keeps_every_part_the_edit_did_not_touch` |
| **A notes page whose text is edited keeps its other shapes** (slide image, slide number, header…): only the body placeholder's text is replaced in the original XML, with the page's original relationships. | `write/keep.rs` (`splice_notes`) | the same test; `keep::tests::a_notes_page_keeps_its_other_shapes_when_its_text_changes` |
| **Document properties are kept**: `docProps/core.xml` and `docProps/app.xml` as they were, with the fields the model changed set (title, subject, creator, keywords, description, category, company), `modified` set to now, `lastModifiedBy` to the caller, the slide, notes and hidden-slide counts made true; elements DeckCraft does not model (`contentStatus`, `revision`, `Manager`, `TitlesOfParts`, `AppVersion`…) stay. **The thumbnail is kept** with its relationship. A deck built on a template (`build_deck {template}`) keeps the template's masters and layouts as they were but not its properties or thumbnail. | `write/keep.rs` (`core_xml`, `app_xml`), `write/mod.rs`, `crates/engine/src/cmd/build.rs` | the same test; `keep::tests::core_properties_keep_what_they_had_and_take_the_changes` |

On the platform's fixture (`board-update.pptx`): `roundtrip_check` was `lossless: false` with 3 missing parts,
8 missing relationships and about 70 lost element counts; now `lossless: true` with no problems. Editing the
text box on slide 4 and the notes of slide 3 then saving changes only `ppt/slides/slide4.xml` and its
relationships, `ppt/notesSlides/notesSlide2.xml` (its text, its three placeholders kept), `docProps/core.xml` /
`app.xml` (`modified`, `lastModifiedBy`, and the creator, which the contract sets when it is empty) and the
content-type and root relationship lists. Every other part is byte for byte the same.

Test status (Linux x86_64, craft-fonts 4391305, 2026-10-31): `cargo test -p deckcraft-model -p deckcraft-pptx
-p deckcraft-format -p deckcraft-engine -p deckcraft-mcp -p deckcraft-cli`: 699 pass, 0 fail (model 83,
pptx 56 + its integration tests, format 19, engine 335, mcp 24 + 6, CLI 12 + 8 + 2, `mcp_contract`
25/25, `mcp_deck` 13/13). Two `chart_embed` assertions changed with the behaviour: an unchanged chart's
workbook keeps its own name. `cargo clippy --no-deps -D warnings --all-targets` on the pptx, engine, mcp
and CLI crates and `cargo fmt --check` pass (model: only the upstream `trendline.rs:468` lint noted above),
as does `cargo check --target wasm32-unknown-unknown -p deckcraft-engine` (the browser build has no clock:
`modified` keeps the model's date there).

Not done: a slide the edit changed is still written from the model, so XML DeckCraft does not model on
*that* slide could still be lost (none was on the fixture's slides). The same goes for an edited layout or
master, a chart whose data changed, and a notes page whose new text has links. The content-type list is
rewritten (each part gets an override, so no type is lost). The test deck is DeckCraft's own deck with its
parts rewritten, not the python-pptx fixture: AGENTS.md §1.1 forbids committing files produced by
PowerPoint, and python-pptx's default template is one.

## Corpus gate D1–D3: SmartArt, theme overrides, legacy drawings kept as written (2026-10-31, whiq-v0.7.6)

The platform's engines corpus check (`docs/engines-corpus/README.md`, run 2026-10-31) found three
losses on open → save with no edit, on public files (`poi-SmartArt.pptx`, `poi-aascu-5864.pptx`,
`poi-alterman_security.pptx`). The rule is v0.7.5's: what the edit did not touch is kept as written.

| # | Loss | Change | Where | Tested by (`mcp_deck`) |
|---|---|---|---|---|
| D1 | A SmartArt graphic's data model was rebuilt from the outline DeckCraft reads: the transition and presentation points and their connections were lost (26 points → 16, 20 connections → 5), the drawing was redrawn, the parts renumbered. | The reader keeps the graphic's five parts (data model, layout, quick style, colours, drawing), each with its relationships (pictures as media items, external links) and the slide's ids for them, and the graphic as read (`Diagram::kept`, `source::DiagramSource`; never saved in `.deckcraft`, never part of comparing). On save the parts keep their names and slide ids; while the diagram is the same as read the data model, layout, style and colours are written as they were (the data model's `dataModelExt@relId` renamed only if the drawing's id had to change), while its shapes are too the drawing is. An outline edit regenerates the graphic as before. Fresh SmartArt part names never take a kept one. | `crates/model/src/source.rs`, `lib.rs`; `crates/pptx/src/read/shapes.rs` (`diagram_source`), `read/source.rs` (`diagrams_as_read`: the reader's later passes and the repair are not edits); `write/shapes.rs` (`diagram`, `kept_part`), `write/keep.rs` (`Namer`) | `a_smartart_graphic_keeps_its_whole_data_model_and_parts_on_save` |
| D2 | A chart's `themeOverride` part and its relationship were dropped (the chart's colours could change): only the embeddings, charts, drawings and media folders were chart sidecars. | `ppt/theme/themeOverride*.xml` (and its relationships) is a chart sidecar; a master's theme never is. It keeps its name (a renamed one stays `themeOverrideKeptN.xml`). | `crates/pptx/src/opc.rs` (`sidecar_part`), `write/chart.rs` | `a_chart_keeps_its_theme_override_on_save`; `opc::tests::sidecar_parts_stay_inside_chart_folders` |
| D3 | An old-style embedded object lost its legacy VML drawing and the preview picture in it; the object's `spid` was stripped for a fallback picture, and the embedding moved to `ppt/media/mediaN.*`. | Slides keep their VML drawing with what it links (it was on the "modelled" list but nothing wrote it); masters and layouts keep theirs too (`Master::kept_parts`, `Layout::kept_parts`, read by `legacy_drawings`). A part that keeps its legacy drawing keeps the object's `spid`. Media read from a file keep their part names (`PackageNames::media`: pictures, media, and embeddings under `ppt/embeddings/`); a kept part of that name is the same part, written once; fresh names never take a kept one. The VML preview lookup also matches `o:spid` (PowerPoint 2007 gives the shape an `id` of its own). | `crates/pptx/src/read/mod.rs`, `read/shapes.rs` (`vml_index`), `write/mod.rs` (`media_part`, masters and layouts), `write/shapes.rs` (`ole_fallback`); `crates/model/src/lib.rs`, `defaults.rs`; `crates/engine/src/cmd/design.rs` | `an_ole_object_keeps_its_legacy_drawing_and_preview_on_save` (a slide object in the 2007 form, a master object in the `mc:AlternateContent` form, then an edit elsewhere on the slide) |

With these, the slide (or master) holding the graphic, chart or object is itself written byte for
byte on a save without an edit (v0.7.5's pass-through: every part it points at now has its own name
and bytes). The test decks are DeckCraft's own with hand-written parts (our own layout, style and
colour definitions, fake object bytes), not the corpus files (AGENTS.md §1.1).

On the corpus files, open → save over MCP stdio with the release binary: `poi-SmartArt.pptx` keeps
26 points and 20 connections, its five diagram parts byte for byte, `roundtrip_check` lossless (was
not); `poi-aascu-5864.pptx` keeps `themeOverride1.xml` linked from chart 3, `vmlDrawing1.vml` linked
from slide 10 with `image5.emf`, and its embeddings under their names; `poi-alterman_security.pptx`
keeps both VML drawings (master and layout 1) with their pictures and embeddings, `roundtrip_check`
lossless (was not). Still lossy on `poi-aascu-5864.pptx`, outside D1–D3: its four empty notes pages
are dropped (D5), so slides 6, 10, 11 and 18 are written from the model, as are slides 24 and 25 (the
writer remakes their tags parts); those lose an empty `p:timing` tree, `a:spLocks` and, on slide 11,
one animation and the transition.

Test status (Linux x86_64, craft-fonts 4391305, 2026-10-31, a shared box at load 15–20): `cargo test
-p deckcraft-model -p deckcraft-pptx -p deckcraft-format -p deckcraft-engine -p deckcraft-mcp -p
deckcraft-cli`: 700 pass, 2 fail (`mcp_contract` `long_work_runs_as_a_job` and
`a_running_call_stops_at_a_safe_point_when_cancelled`: a poll that came before the job's stage, a
30,000-command batch that finished before the cancel reached it; neither touches a save). With the
release build, `cargo test --release -p deckcraft-cli --test mcp_contract --test mcp_deck`: 25/25 and
16/16; `python3 tests/mcp-contract/smoke.py` passes. The three new tests failed before the change
(D1: 10 points and 3 connections of 14 and 10; D2 and D3: the parts missing). `cargo clippy --no-deps
-D warnings --all-targets` on the pptx, engine, mcp and CLI crates and `cargo fmt --check` pass
(model: only the upstream `trendline.rs:468` lint).

Not done: a SmartArt graphic whose drawing part is missing still becomes a kept object (as before);
one whose outline is empty is still written as a plain group. A slide edited elsewhere writes its
SmartArt and objects whole but itself from the model, as in v0.7.5.

## A resized letterboxed picture keeps its own aspect (2026-11-02, whiq-v0.7.7)

`build_deck` places a picture `contain`: the whole picture centred in its box, padded through
negative crop. `set_bounds` / Size & Position then kept that padding while the box changed shape,
so a figure placed in a 3:1 slot and resized to its own 1.35:1 showed at 44% of its width — six
squeezed figures in a pilot customer's deck. Now a picture that is only padded (no real crop) gets
its padding worked out again for the new box from its own aspect (recovered from the old box and
padding); a box resized to the picture's own shape has no padding at all. A cropped picture is left
as it was. `crates/engine/src/cmd/shape.rs` (`letterboxed_aspect`, `refit_letterbox`); tests
`whiq_letterbox_tests` (the pilot's numbers, and a cropped or unpadded picture left alone).

## Undo the call: one failed call applies nothing (owner, 2026-11-05)

When one call fails half way, the presentation goes back to exactly how it was before the call and
the error says "nothing of this call was applied — send it again (fixed)". The `batch` rule is kept:
an error keeps the steps before it (each step itself whole or nothing), a cancel undoes the batch.

| What broke before | Now | Where | Test |
|---|---|---|---|
| A tool made of several commands kept what ran before the one that failed, and did not say so (`format_shape`: the fill stayed when the line or text failed; `edit_chart`: the type stayed when the data failed; `add_shape`, `insert_picture`, `set_bounds`, `replace_text`, `delete_shapes`, `delete_slides` likewise) | The open presentations are taken (cheaply: content is shared) before such a tool runs and put back whole on its error — content, selection, undo history, saved state; the edit counter only goes forward. In a batch the failed step says "nothing of this step was applied" | `crates/mcp/src/rollback.rs` (`Before`), `tools.rs` (`WHOLE_OR_NOTHING`, `call_whole`) | `tests_undo` `format_shape_that_fails_half_way_keeps_nothing_and_says_so`; `rollback` unit tests |
| `add_text_box` dropped a size, colour or alignment it could not apply and answered success | Such a value fails the call, and the box it inserted goes too | `tools.rs` | `add_text_box_whose_formatting_fails_adds_nothing` |
| A panic inside a call auto-saved the half-done presentation and said "retry the call" | The presentations go back as the call found them (one it opened is closed, one it closed comes back), then the active one is auto-saved; the error says nothing of the call was applied. The `_panic` test hook now fires after the call's work | `server.rs` (`call`) | `a_call_that_panics_after_its_work_is_undone_before_the_work_is_saved` |
| `build_deck` with `path`: a failed save left the built deck open, so a retry built a second one | The deck is closed, the presentation active before is active again, and the error says so | `crates/engine/src/cmd/build.rs` | `whiq_a_build_whose_save_fails_keeps_nothing_open` |
| The `batch` description read as if an error undid the batch; a cancel that landed inside a step (not between steps) kept the steps before it | The description says what happens: an error keeps the steps before it (send the failed step onwards), a cancel undoes the whole batch — now also when it lands inside a step; the error's `next_step` says which | `tools.rs` (`batch`), `server.rs` (`outcome`) | `a_batch_error_keeps_the_steps_before_it_and_nothing_of_the_failed_step` |

Not covered: with `--connect` (a running desktop app, no in-process session) nothing can be put back;
those errors stay the tool's own (`insert_picture` and `add_text_box` still say what was inserted).

## Desktop-only tools are not listed headless (2026-11-27)

The platform runs the server headless. There `screenshot` can only answer that it needs the desktop app, and `call_app` —
described as desktop-app only — reaches only what the headless session answers, each of which has a tool of its own
(`engine.execute` / `command` / `ui.menu.invoke` run_command, `engine.commands` list_commands, `document.inspect`
inspect_document, `ui.pointer` pointer, `ui.key` key, `ui.text` type_text, `ui.tool.select` select_tool, `ui.render` /
`app.renderSlide` render_slide, `app.open` / `save` / `export` open_presentation / save_presentation / export), except
`ui.inspect`, which headless gives only the active drawing tool (set with select_tool). `tools/list` now lists the two only
when the app is attached (`--connect`): hidden, not removed — a call still answers (screenshot that it needs the app, call_app
as before). With the app every tool is listed as before, annotations unchanged. `crates/mcp/src/tools.rs` (`DESKTOP_ONLY`,
`listed_tools`); `server.rs`; the runtime's quick `tools/list` (`runtime.rs` `fast_answer`, with `has_ui` read from the
backend once when `serve` starts, so it never waits on the server).
Test: `crates/mcp/src/tests.rs` `desktop_only_tools_are_listed_only_with_the_app` (headless every tool but the two, named in
the test; screenshot answers that it needs the app, call_app still answers; with an attached app every tool, the two's
annotations and `caller` checked) and `runtime.rs` `the_quick_tools_list_hides_desktop_only_tools_headless`.

## Item 26: no limit of ours the caller is not told about (2026-11-28)

The platform's ledger item 26 (the owner's nine rules for the limits inside the engines we own, 2026-11-28), as GridCraft's and
WordCraft's. Every row of the inventory (`docs/item26-inventory/deckcraft.md` in the platform) is refused in words, said in the
answer or the tool's description, marked `AGREED LIMIT (owner, 2026-11-28)` with its reason, or removed.

- **One answer size** (rule 2) — `crates/mcp/src/answer_cap.rs` (the platform's rule, as WordCraft's): over 131,072 characters an
  answer is cut by structure and saved whole in the write root (`result_truncated`). A reading tool pages by size with
  `continue_from` (or `offset` / `limit` on the list tools); a tool that changes the presentation is never called again for the rest
  (that repeated its changes: build_deck, replace_text, run_command…). `--max-result-bytes` and `max_bytes` are gone, and so is the
  cutting of long strings with no way to the rest. render_preview / export_markdown fit one answer (12 KiB kept for the rest of it);
  the text block is the compact JSON.
- **Lists** (rule 3) — a tool that changes the presentation shows 25 of each list with `<list>_total` / `<list>_note` naming the
  file; find_text gives every match its shape name and paragraph (past 2,000 they had none); the recovered files are all listed
  (past 500 / 50 they were left out; the start-up message named 5 with no word of the rest).
- **Wrong input refused in words** (rule 1) — an argument of another type ("0", "yes", "12pt", "a, b"), a required argument left
  out, a render scale outside 0.05–8, an export scale outside 0.01–16, handout slides a page outside 1–9, a PDF dpi outside 36–600,
  slides that are not slides of the deck, delete_slides entries that are not indices, a table's font size outside 6–40 pt or rows
  a slide outside 1–500, and CLI values out of range (`--busy-after-ms` 0 means at once, `--idle-evict-secs` 0 never) are refused —
  each was clamped, dropped or read as something else.
- **Faults fixed** — finished jobs were let go by the key's text (job-10 before job-2); recovered file names and OLD_ copies stopped
  at 999 / 9,999; an engine message past 600 characters was cut; a call without `caller` kept the previous call's author; the stale
  spill sweep took an age it never used.
- **Thresholds visible** (rule 7) — an image export whose scale was lowered to fit the renderer's largest picture (16,000 pixels)
  says so; build_deck's description says what a layout holds (bullet levels 0–4, 4 KPI cards, a chart's 4 series, one call's 2,000
  specs / 5,000 slides / 200 table slides).
- **Timers, memory, necessary and desktop limits marked** (rules 5, 6, 8); server_status gives `max_answer_chars`.

## Not done / known limits

- By design, not a gap: busy is per process — one worker serves calls in order (one process per
  caller and document is the platform's model); a running call stops at its next safe point on
  `cancel` (§7), and long work runs as jobs alongside it.

## Test status (Linux x86_64 container, 2026-10-17, after round 2)

- Release binary, built with the release recipe (§9: `CRAFT_FONTS_DIR` at craft-fonts `43913056`,
  `CRAFT_FONTS_REQUIRED=1`): `cargo test --release -p deckcraft-cli --test mcp_contract --test
  mcp_deck` — 24 passed (17 contract, 7 deck); `python3 tests/mcp-contract/smoke.py` passed.
- `cargo test --no-fail-fast` over every crate plus `deckcraft-cli`: 1648 passed, 12 failed, 6
  ignored. All 12 failures are in `deckcraft-ui-egui` and have one cause, `Failed to create render
  state: CustomNativeAdapterSelectionError("No adapter found")` (egui_kittest needs a GPU; the
  container has none). The desktop app `apps/deckcraft` does not build here (no ALSA headers for
  `alsa-sys`). Everything the headless binary uses is green.
- `cargo check --target x86_64-pc-windows-gnu -p deckcraft-cli` passes (the Windows memory and
  checkpoint code type-checks); it was not run on Windows or macOS.

### Item 26, after the blind review (2026-11-28)

- Every answer is held to the rules, whatever adds to it: the warnings, the renamed files and the recovered files go in before the
  list rule and the answer rule (a batch's 4,000 warnings, 700 recovered files took answers past them); a job's result, the
  fast path's server_status (now compact) and every error (a message can echo what was sent) are held to them too.
- A reading tool's page whose first item is larger than the page keeps that item (cut by structure, saved whole) and moves on;
  it kept none and named the same offset for ever.
- find_text lists each paragraph a match is in once (`paragraphs`, a match's `p`); every match carried its own copy (one
  45,000-character paragraph searched for "ab": 15,000 copies, 2.6 GB), and it pages by its matches.
- `continue_from` is no common argument: a tool that changes the deck takes it as an unknown argument, said and not used. The
  common arguments are typed (`overwrite: "yes"` was read as false). Enum values and a schema's minimum / maximum are checked
  (a slide of -1 was read as the default, perPage 7 drawn as 9).
- run_command and batch check each command's params against its own doc: an unknown one is said, one the doc types (bool, index,
  a list of values) sent as another type is refused; a transition's duration past 59,000 ms (PowerPoint's longest) and a dpi of
  another type are refused (they were cut and read as the default); window.next past the last presentation is refused.
- export of a name whose extension DeckCraft does not write (.svg, .bmp) is refused (it wrote a .deckcraft zip under that name);
  set_bounds of an id that is no shape is refused (it answered ok).
- Said: a kpi slide's cards past 4, a table chart's columns past 4, an image slide's full-width pictures past 2 and overlays past
  2,000 (warnings); a PDF's layout, paper, dpi and the defaults used; the image export's scale; add_text_box's default height.
  slideCount 0 is refused (it gave one slide). `--busy-after-ms` has no upper bound (600,000 was a cap nobody agreed); the help no
  longer names `--max-result-bytes`.

### Item 29.3 (2026-11-29)

A cut answer is saved whole in the write root, as written above: the whole copy of server_status and of an error the server answers itself (an unknown job, busy, a cancelled call) went to the system's temp folder, where
neither the platform (it reads a cut answer from the engine's write root only) nor an agent could reach it. Contract test:
`a_cut_answer_is_saved_whole_in_the_write_root`.

A call's heartbeat (the progress note sent when no step is counted) comes first a second after the call began, not at once, as in
WordCraft, where a heartbeat at 0 s went out with a quick call's answer and the MCP client, which reads notes after answers, logged
it as a progress of a call it no longer knew ("Received a progress notification for an unknown token"). Here the ticker had not
been seen to do it (the contract test `a_quick_call_gets_no_progress_with_its_answer` passes with or without the change). A note for a counted step is still sent when the step is done, so one sent just before an answer can still be logged that way;
the platform reads such a note as the engine being alive (its liveness check, craftSupervisor.ts).

## Item 29.8: fourteen tools, every other action a command (2026-11-30)

The owner's tests on the tools (White Hat IQ ledger item 29.8, `docs/ITEM29-OFFICE-CRAFT-TOOLS.md` in the platform): 43 tools became 14
for the agent — `list_commands`, `execute`, `batch`, `new`, `open`, `save`, `close`, `build_deck`, `inspect`, `export_markdown`,
`render`, `server_status`, `job_status`, `cancel` — and two for the platform, marked `_meta["whiq/audience"] = "platform"`:
`render_preview` and `evict`. `pointer`, `select_tool`, `key`, `type_text` (with `screenshot`, `call_app`) are listed with the desktop
app only: headless nobody sees them, and the commands do the same work.

- **Names.** `new_presentation`, `open_presentation`, `close_presentation`, `run_command`, `render_slide` are `new`, `open`, `close`,
  `execute`, `render`; `inspect_document` and `inspect_slide` are `inspect` (`slide` for one slide's shapes); `save_presentation` and
  `export` are `save`. Errors, job records and notes name them so; no old name is kept (short aliases: `status`, `job(s)`, `stop`,
  `commands`, `run`, `load`, `open_file`, `save_as`, `save_file`, `new_deck`, `open_deck`, `save_deck`, `build`).
- **save**: .pptx, .potx, .ppsx and .deckcraft save the presentation (it is on that file after); any other format writes a copy and the
  presentation stays on its file — png / jpeg (a slide or every slide), pdf, gif, outline — with the export's jobs and stages for a
  large deck. An extension DeckCraft does not write is refused in words (it was saved as .deckcraft). A copy-only argument on a save
  is said in `warnings`. A copy in a native format is the command `file.export`. **new** takes `template` and `size` (file.new's).
- **Removed, the command does it**: find_text `text.find` (each match's shape name, each paragraph once), replace_text
  `text.replace`, set_text `text.set`, set_notes `slide.notes`, add_slide `slide.new`, go_to_slide `slide.go`, insert_chart
  `insert.chart`, select `edit.select`, add_overlays `picture.overlay` (itself removed in item 64), adopt_template `design.adoptTemplate`, edit_chart
  `chart.type` / `chart.data` / `chart.options`; delete_shapes `edit.delete` (an empty `ids` refused; the answer names the shapes),
  delete_slides `slide.delete {indices}` (last first; any entry that is not an index refuses all), set_bounds `shape.sizePosition` (a
  shape not on the slide refused; a picture keeps its aspect ratio unless `lockAspect: false`, each picture's answer says which side
  followed), add_shape `shape.insert` (`fill`, `line`), add_text_box `insert.textBox` (`size`, `color`, `align`), insert_picture
  `insert.picture` (`x`, `y`, `w`, `h` or `rect`, the aspect rule), insert_table `insert.table` (`data`, now in its summary), and
  format_shape the new command `format.shape` (fill, outline and text formats in one step, listed by `list_commands`). A step of
  several commands is whole: one that fails leaves the presentation as it was. The types the tools checked are checked on these
  commands (a number sent as text, a flag as a word, an index below 0 refused in words). `list_jobs` is `job_status` without a
  job_id; `roundtrip_check` is `open`'s.
- **execute** takes `slide` (made current first, as a batch step does); **batch** takes commands only (`{command, params, slide}`):
  every step's command is known, and none is a lifecycle command, before any runs.
- **Lifecycle.** `file.new`, `file.open`, `file.openBytes`, `file.save`, `file.saveAs`, `file.saveTemplate`, `file.close`,
  `deck.build` are refused by `execute` and in a batch, naming the tool that does it.
- **A command that only reads** (the engine's query commands: `text.find`, `slide.inspect`, `shape.inspect`…) pages a long answer by
  size (`continue_from`), as the read tools did, not the list rule of a call that changes something (25 shown, the rest in a file).
- **The files a command reads**: `execute` and `batch` carry `_meta["whiq/files"].commands` — the commands that read a file the call
  names and the params naming it (`insert.picture`, `insert.audio`, `insert.video`, `picture.change`, `slide.reuse`, `review.compare`,
  `design.adoptTemplate`, `design.browseTheme`: `path`; `insert.photoAlbum`: `pictures[].path`), so a supervisor stages those files as
  it stages a tool's `read` arguments. The contract test checks the list and that each is a command.
- **insert.chart takes `title`**: the chart, then its title (chart.options), as one step. The tool insert_chart took a title and
  passed it to the command, which never read it: a title asked for was dropped silently (before item 29.8 too). Listed by
  list_commands with the other route parameters (found by the argument map of item 29.8).
- **Found by the before/after jobs of item 29.8, fixed:**
  - `draw.ink {points, tool?: pen|highlighter|eraser}`, a command of the MCP: the Draw tab's pens through points, as the tools
    select_tool and pointer drew ink headless (they are listed with the desktop app only since item 29.8, and no command made ink).
  - The instructions give the common commands' key parameters (text.set, chart.data, slide.notes, text.replace, edit.delete, …) and
    say to look a family up with list_commands {filter: "chart."}, not the whole list (about 73,000 characters).
- **`documents_touched`** on every answer that opened, closed, saved or changed a presentation: `{opened: [{document, path}], closed, saved: [{document,
  path}], changed}`, from each presentation's content and save count before and after the call (the engine counts saves:
  `DocState::saves`). The open job's result carries it too. The platform tracks presentations from it.
  An opened presentation carries its file (`{document, path}`: none for a new or template-built one, the saved file for one built
  with `path`; also on an open run as a job), so a supervisor knows which file a document is on from the answer.
- **Found by the blind review of item 29.8, fixed:**
  - `documents_touched.active`: the presentation active after the call, when the call changed which one is (also on an open run
    as a job).
  - An error answer carries `documents_touched` too: a batch that stops at a failure keeps the steps before it, and says so.
  - `_meta["whiq/reads_when"]` on execute and batch: text.find, the command of find_text (`commands::READ_COMMANDS`). The platform
    lets a planning chat and its read-only advisor run it. A command's answer pages by size only for these: the engine's flags (no
    journal, no undo) are also on text.compose, which changes the text, and file.render, which writes a file.
  - The `commands` file map lists the files more commands read: insert.photoAlbumEdit (`pictures[].path`), smartArt.picture,
    transition.sound, file.renderPreview, file.exportMarkdown.
  - file.adopt is the tool `open` (refused in execute and batch, as the other lifecycle commands are).
  - The `jobs` alias of job_status is gone; the contract and descriptions no longer offer `caller` or `async` (the platform sets one
    and hides both).
- **`would_drop`** (owner, D2 A): `open` of a .pptx, .potx or .ppsx says what a save would drop and how to proceed; nothing when
  nothing would (an open that runs as a job checks on its own thread, and the job's result says it). The check reads as not lost what
  a save leaves out that means nothing: a notes page with nothing on it (with its relationships), a relationships part (its
  relationships are compared one by one), PowerPoint's revision ids (`p14:creationId`, `p14:modId`, `a16:creationId`), a properties
  element with nothing in it, a text run with no text, "no warp", "no transition", an animation list with no animation. Measured on
  31 real files (Apache POI's test decks, LibreOffice and python-pptx templates, the platform's fixture): 26 open with nothing to
  drop; the 5 others each lose something real — a shape's locks, an animation re-expressed as a fade, bullets' "follow the text"
  overrides, text effects, ActiveX controls and macros, a macro hyperlink, a Mac-only vector copy of a picture — and say so.
- **Engine.** `check_params` read an open list of values ("rect|roundRect|… (see shape.presets)") and one with a type in it
  ("string|null", "n|null") as a closed set: `shape.insert {preset: "line"}` and `chart.options {title: "Q3"}` were refused
  (the tools that called them skipped the check). Both are taken now; a closed list still refuses.
- Tests: `tests::every_answer_names_the_presentations_it_touched`, `open_says_what_a_save_would_drop`,
  `the_commands_do_what_the_tools_they_replaced_did`, `a_command_that_only_reads_pages_like_a_read`,
  `roundtrip::what_a_save_leaves_out_that_means_nothing_is_not_a_loss`, `cmd::tests::an_open_list_of_values_takes_any_and_a_closed_one_refuses`,
  contract `open_says_what_a_save_would_drop`; every earlier test rewritten to the tools and commands above, its assertions kept.

## Item 29.8.2: what a save dropped from a PowerPoint file (2026-12-01)

Found by the corpus sweep of item 29.8 (`open`'s `would_drop`); the 31-deck sweep now finds nothing a save drops, except the macros
of a macro-enabled deck named .pptx, which a .pptx cannot hold (below).
- **An unchanged save rewrote slides it should have kept**: every slide linking a notes page with no text failed the keep check
  (those notes pages were not written), so it was written from the model and lost what the model does not hold. Notes pages the
  file had are written now (`writes_notes`). Comment parts keep their names and are kept as they were; a new part nothing links is
  not written (`keep::drop_unreachable`).
- **What an edited slide lost** (written from the model), now held by it: the locking attributes beyond PowerPoint's Lock
  (`Shape::locks`: noSelect, noTextEdit, a lone noMove…); a bullet's font, colour and size that follow the text (buFontTx, buClrTx,
  buSzTx) and an underline that does (uLnTx, uFillTx), each one choice with its explicit form, as DrawingML inherits them, and
  the explicit forms that were not held (a bullet size in points, buSzPts; an underline's own line, uLn); a run's
  own effect list, even an empty one ("no effects", over the layout's); Action Settings' Run macro, Object action and None
  (`Action::Macro`, `ObjectAction`, `NoAction`, also in shape.action); the shape properties' extensions (Office 2010's hidden fill,
  line and effects); a custom geometry as written (its guides, handles, connection sites, arcs) while its outline is unchanged
  (`Shape::kept_geom`); the effect's behaviours PowerPoint wrote (Zoom "slightly", Boomerang… re-expressed as DeckCraft's own or a
  fade), kept per paragraph of a build and written back while nothing they animate changed (`Animation::kept`; a changed effect is
  written from the model); how a build's later paragraphs start (`build_next`: on click where PowerPoint had it); the presentation's
  default paragraph style (`defPPr`).
- **ActiveX controls** are kept in a .pptx, as PowerPoint keeps them: their parts with the slide, the controls themselves
  (`Slide::controls`); a control's picture is written inside it, and a control whose picture was deleted goes with it.
- **Macros**: .pptm, .potm and .ppsm open and save (format `pptm`…) and keep the VBA project; a save as .pptx, .potx or .ppsx drops
  it, as PowerPoint does, and the answer says so (`macrosDropped`, naming the format that keeps it).
- **The Mac PDF of a picture** (PowerPoint for Mac's `mc:Choice Requires="ma"`) is kept (`PictureFill::mac_pdf`) and written back
  around the picture every other reader shows.
- Not kept for an edited slide, by choice: the ids PowerPoint regenerates (a shape's `a16:creationId`, a table's row and column
  ids: were they kept, a duplicated shape or row would carry the same id), and elements that say nothing (an empty locking element, a
  paragraph property with only an empty default run, an empty tile rectangle, a transition with no effect, sound or timing).
- **From the blind review, fixed:** the Mac PDF is one of the deck's pictures (copied with a reused slide, kept by a deck made from
  a template) and goes when the picture is changed, given an artistic effect or its background removed; the comment parts and
  their authors parts are kept as they were together or written together (kept apart, a comment named an author id the rewritten
  authors part no longer had); a duplicated, pasted or reused slide's controls follow their pictures' new ids and its effects keep
  their behaviours (the shape's id is filled in when written); a build's later-paragraph start is kept only where it differs from
  DeckCraft's own; a bullet size given replaces the file's size in points, and a size in points is drawn only when no percentage is
  set (as written); Lock and Unlock set and clear every attribute of PowerPoint's Lock, a file's lone noMove among them.
- Tests: `tests/whiq_fidelity.rs` (an unchanged .pptm save keeps the slide and the macros as they were; an edited slide keeps all
  of the above; a .pptx save drops the macros and keeps the controls; a changed effect and a deleted control picture are written
  from the model; a duplicated slide keeps its controls and effects, Lock/Unlock; comments keep naming their own authors when a new
  author comments — it fails without the fix); `tests/roundtrip.rs` literal.


## Item 30: upstream fixes taken, and faults of ours fixed (2026-12-04)

- Upstream picks and ports: a deck with a modern comment saved unreadable (`xmlns:a`/`xmlns:r` on `p188:cmLst`, #974); a
  table's right-to-left direction (`a:tblPr/@rtl`) read and written (328b4ed2), so editing a slide no longer drops it; PDF
  export keeps only the links a slide show opens (http, https, mailto; 8fd1c171, 8c4907a6, afb52aee, 920925ab); previews: an
  empty line takes the size of the mark that ends it (#780), table text takes the master's other-text style (aa6f45ba,
  7f2955be), a variable font's named instances answer to their Windows names ("Montserrat SemiBold", 20553865), the Arabic
  Letter Mark sets a paragraph's direction (#2149), a series' own data-label setting decides its labels (#868, aed303e5) and a
  series' `c:delete` hides them (ea97b18c), line series draw their value labels (8d51427d), a line series' legend key is its
  line with its marker and a pie's keys take the slices' own colours (0175c6c2, 6df9331b), Wingdings, Symbol and Monotype
  Sorts codes draw their Unicode look-alike when the font is missing and a bullet no face draws is a dot, not a box (the Symbol
  encoding #896, 29296c87, f3de3f71, 6cee207f, 77d0ad61, 65826295, 9d32bc4d; the text crate is one file here, so by hand);
  handout pages take 1, 2, 3, 4, 6 or 9 slides, as PowerPoint (4bed9b6c).
- Indexes and ids (upstream 70244c89, 65564cfc, fc18a78e, 6523a49f, 1bdd63da picked; 35a9b812, 443f5034, c3e9bd07,
  72ac3271, a883d6b2, 7c47d0a9, 4ca6a795 by hand), and ours past them: every index argument is read strictly (a negative,
  fractional or text index is refused, never taken as absent and the selection edited instead), and an index past what it
  names is refused instead of clamped to the last or answered with success having done nothing — slides, sections,
  animations, layouts and masters, transitions, comments, Insert Table rows and columns (1 to 75, PowerPoint's), WordArt
  (0 to 5) and shape styles (0 to 41), background styles (1 to 12), adjust handles, connection sites, the Selection pane order,
  table rows, columns and cells. A shape or slide id list with a bad entry, or naming one that is not there, is refused (it was
  dropped while the rest were edited). An animation trigger, a `text.replace` place and a spelling change's shape that are not
  ids are refused. Upstream 1bb40846 (a huge table index appended a row at the end) and the Selection pane's "an index past the
  end clamps" give way to the refusal; the pane's drag never sends one. Upstream 7c47d0a9's cap on a `cells` list (100,000) is
  not taken: every entry is checked, none dropped.
- `roundtrip_check` compares attributes too (`{ns}local@attr="value"`; ids and relationship ids a save renumbers, `spid`,
  VML's `href`, and PowerPoint's spell-check bookkeeping `dirty`/`err` left out; `true`/`false` read as `1`/`0`): a setting a
  save drops (a table's `rtl="1"`) loses no element and was reported lossless. Quiet on the platform's office-edit sample and
  the built-in sample deck as opened, which is when it runs (on open).
- Blind review, judged and fixed: `slide.delete` with `ids` that is not a list deleted the selection; an empty `ids` acted
  on the selection (refused now, so a filter that matched nothing edits nothing); every command taking shapes by id checks
  they are there (deleting, animating, distributing, a comment's or a trigger's shape); Rename and Delete Layout with no
  layout selected took the master's first (the Title Slide layout); `table.selectCells` on a shape that is not a table; a
  freeform's `path`, SmartArt's `addNode` index, a custom show's slides, the show's from/to (slide numbers from 1, both or
  neither, in order), a waterfall's subtotals, `comment.next`'s index and a null slide index are read strictly and refused
  past what they name; the refusal test checks each message (one case named a command that does not exist).
- Not taken: legend entries' own text size, weight and colour (upstream #2075): it rests on upstream's chart text styles,
  which this fork's reader and writer do not have; the keys are taken.
- Release: the fonts come from this fork's `craft-fonts` branch (storytold/craft-fonts 4391305, tree 93881ff, checked at build).

## Item 63 (2026-12-09): `build_deck` removed; one reading of a chart kind

- **`build_deck` / command `deck.build` removed** (owner, 2026-12-09, White Hat IQ ledger item 63.3: "remove all 3 'build' tools
  from each engine"). It built a whole deck from a JSON spec of the platform's own nine layouts, drawn as text boxes at fixed
  positions and sizes (16 pt bullets, 12 pt tables) on "Title Only" slides. A deck is made as in PowerPoint, in one `batch`:
  `slide.new {layout, title, body}` fills the layout's own title and content placeholders at the master's sizes (the default
  master's body is 28 / 24 / 20 / 18 pt by level, shrinking on overflow; a company template's own sizes when the deck starts
  from it), then `insert.table`, `insert.chart`, `insert.picture` with their `rect`, `slide.notes`, and every default is changed
  afterwards as a user would. Gone with it: the platform grid, the nine layouts, the four preset themes and its warnings; kept:
  `picture.overlay` (§3) and `design.adoptTemplate` (§4), which lived in the same file. The contract tests that made decks with
  it make them PowerPoint's way (`tests/mcp-contract/common` `native_deck`); `the_nine_layouts_each_with_speaker_notes`,
  `a_long_table_pages_over_slides_with_its_header`, `build_deck_overlays_land_on_the_visible_picture_of_a_letterboxed_drawing`
  and the build cancel test went with the tool. The memory-eviction contract test makes its unsaved work with `new` and
  `execute slide.new` (one call could make it before).
- **63.1 — one reading of a chart kind** (fault): `build_deck`'s chart kind "bar" was written as a column chart (a leftover of
  the platform's old pptxgenjs writer), while `insert.chart` read "bar" as PowerPoint does (horizontal). Now `insert.chart` and
  `chart.type` read the kinds the same way — PowerPoint's names, `bar` horizontal, `column` vertical — and a name neither knows
  is refused with the list (it was drawn as a column chart without a word). Test: `insert.rs`
  `whiq_chart_kinds_read_as_powerpoint_and_an_unknown_kind_is_refused`.

## Item 63 review (2026-12-09): a table's and a chart's data read whole or refused; text for a missing box refused

- **insert.table `data`**: a number or true / false is its text, null an empty cell; without `rows` / `cols` the table takes the
  data's size; more rows or columns than the table, a row that is not a list or a cell that is an object is refused in words. A
  number was left empty and rows past `rows` dropped, without a word.
- **insert.chart / chart.data `series`**: each value a number, a number written as text ("2", as the chart's data sheet reads what is
  typed) or null (an empty point); anything else is refused (it became an empty point). A series without a name is "Series N", as
  PowerPoint names it. **chart.data `levels`** past the chart's 16 are refused (they were cut).
- **slide.new** refuses a `title` or `body` for a layout without that box (it was dropped), and a body never goes into a date,
  footer or slide-number box.
- Test: `item63_review_slide_table_and_chart_inputs`.

## Item 64 (2026-12-10): no format of our own; names and parameters as listed, others refused in words

- **`picture.overlay` removed** (finding A2): marks on a picture are shapes drawn over it, as in PowerPoint. Its one capability the
  shape commands lacked, placing in percent of the picture, moved: `shape.insert`, `insert.textBox` and `shape.freeform` take
  `percentOf: <shape id>` (`rect` / `points` in percent of that shape's box) and `relativeTo: box|image` (on a picture, `image`
  measures the visible picture inside a letterboxed box — `visible_picture`, kept from the overlay code). A rect that is not four
  numbers, `percentOf` without a `rect`, `relativeTo` without `percentOf`, `image` on a shape that is not a picture, a shape not on
  the slide and a rotated shape (a percent measures an unrotated box) are refused in words. The rest of the overlay code (its rows,
  its theme reading, its inline-Markdown labels) went with it; `build.rs` is now `template.rs` (`design.adoptTemplate` only).
  Tests: `deck.rs` `marking_up_a_picture_in_percent_renders_every_mark` (the old regression slide's pixels and DrawingML, drawn
  with shape.insert / shape.fill / shape.line / shape.freeform / insert.textBox), `percent_of_a_picture_places_each_mark_on_it`,
  `percent_placing_is_refused_in_words_when_it_cannot_be_read`; `insert.rs`
  `percent_of_the_image_measures_a_letterboxed_picture_inside_its_padding`; `smoke.py` marks its site plan the same way.
- **shape.freeform**: a point that is not two numbers is refused in words (it was skipped); the unagreed cut at 20,000 points is
  gone.
- **64.1, a param a command's doc does not name is refused** (it was a warning, and the command ran without it), naming the params
  the command takes; `format.shape` and `draw.ink` the same. A command that reads `ids` takes one `id` too (its `targets`). Docs
  that left out params their commands read now name them: `shape.insert` (`adj`, `flip`), `animation.set` (`start`, `duration`,
  `delay`), `animation.timing` / `animation.options` (`ids`), `edit.cut` (`ids`), `format.paragraph` (`lineSpacingPt`),
  `insert.chart` (`title`: the engine reads it, so the server's own title step went), `show.setup` (`all`).
- **Rule A (owner, 2026-11-28), names as listed**: a tool, a command or an argument by its exact name. The aliases (`open_deck`,
  `load`, `run`…), case and spelling matching (`Slide.New`, `slide_new`), argument aliases (`file` for `path`, `cmd`, `idx`…)
  and an unknown argument read as a warning are refused, with the closest names (`not_found` for a tool or command,
  `invalid_argument` for an argument); arguments that are not an object are refused. `continue_from` stays the reading tools'
  continuation (item 26): a tool that pages with `offset` reads it as its offset. The test hooks' `_panic` / `_delay_ms` are the
  server's, not a tool's.
- Tests: `contract.rs` `names_and_arguments_are_taken_as_listed_and_others_refused_in_words`, `crates/mcp`
  `unknown_arguments_and_params_are_refused_in_words`, `contract::tests::names_are_taken_exactly`,
  `args_are_taken_by_their_names_and_others_refused`. A contract test that sent `document` inside a command's params (it was
  dropped with a warning and the command ran on the active presentation) sends it as the tool's argument.
- **Found by item 64's before / after test, fixed.** Text given to a line or connector (`shape.insert {preset: "line", text}`) was
  dropped and the call answered ok, so an arrow's label went missing; it is now refused in words naming insert.textBox (in PowerPoint
  a line holds no text), and shape.insert's parameters say so. The instructions give a picture's markup in one batch (a box and its
  outline, an arrow by a line and its arrowhead, a label in a text box; how a line runs; a shape's text colour with fill none). Test:
  `text_on_a_line_is_refused_in_words`.
- **Item 64's blind review, fixed.**
  - `shape.fill`'s `pictureProps` was described after the closing brace, so the strict check refused it: it is inside now.
  - A `rect` that is not four numbers, or has a negative width or height, is refused naming it (`rect_param`): a negative extent
    was flipped without a word (a flip is arrange.flipHorizontal / flipVertical), and a malformed rect put the shape at the default
    place (insert.icon, picture, table, chart, audio / video, action button, a master placeholder).
  - `text.set` on a line or connector is refused as shape.insert's text is (it was kept and never shown); `cell` on a shape that is
    not a table is refused (it was dropped), and a `cell` that is not [row, column] too.
  - `percentOf` a shape inside a group is refused (its box is in the group's own space: the mark landed elsewhere); a flipped
    picture's visible part (`relativeTo: image`) is mirrored, its padding on the side it shows.
  - The instructions' markup example sets the rect's text colour (format.color): with fill none its text was white.
  - Tests: `lines_rects_groups_and_flips_are_taken_as_shown`; the soak's floor is one edit in 11 steps (its hostile rect is refused
    now, not made a shape); the CLI's describe and roots tests updated to the current descriptions and tool names.
  - `overwrite` is an argument of the tools that write a file (save, execute, batch, export_markdown, render, render_preview — in
    their schemas), refused on any other (it was a common argument every tool took and most ignored). The instructions no longer say
    an unknown argument is ignored with a warning (it is refused). Test: `overwrite_only_where_a_tool_writes`.
- **Item 64.3 and 64.4 (owner, 2026-12-10).** list_commands takes `query` (it was `filter`), `offset`, `limit` and answers {items,
  total, offset}. A batch whose step fails is undone whole, as GridCraft's is, unless keepGoing (it kept the steps before it).
  Tests: `a_batch_error_undoes_the_batch_and_nothing_of_the_failed_step_stays`, `a_failed_batch_says_what_it_changed`, the
  contract's list_commands paging.
- **Item 71 (2026-12-12): the table styles are PowerPoint's own.** The 37 styles DeckCraft offers (No Style, Table Grid, Light
  Style 1 and 2, Medium Style 2 and 4, Dark Style 1, each plain and in Accents 1–6) are written as PowerPoint's built-ins: the
  table carries PowerPoint's GUID and the file holds no definition of ours, so PowerPoint shows its own style under its own
  name. Before, 34 of them went in as custom styles ("DeckCraft Medium Style 2 - Accent 2") with GUIDs and a look of our own;
  Medium Style 2 - Accent 2's GUID was mistyped, so a PowerPoint file in that style was not recognised. `table.style` takes
  PowerPoint's name, our id, PowerPoint's GUID or a style the deck defines, and refuses anything else naming the styles there are
  (it stored any text and saved it as Medium Style 2 - Accent 1), and takes a GUID a table in the deck already has. A style is
  drawn from the deck's own definition of it, found by PowerPoint's GUID too (a style chosen by name was drawn with our
  approximation while the deck defined it). Reused slides bring the source deck's table style definitions. DeckCraft's own
  drawing of a style the deck does not define is unchanged (approximate). Tests: `every_style_is_powerpoints_own`, `a_table_style_is_named_as_powerpoint_names_it`.

## Item 72 (2026-12-12): Compress Pictures takes PowerPoint's resolutions

`picture.compress` took any ppi from 36 to 1200 and defaulted to 220. It now takes PowerPoint's: 330 (HD), 220 (Print), 150
(Web), 96 (E-mail) or "highFidelity" (the pixels kept, cropped areas still deleted when asked); left out, the presentation's
default resolution (`p14:defaultImageDpi`, read and kept), else PowerPoint's own default, High fidelity. A picture in a group is
compressed for the size the group shows it at (its own size was used). Each picture left as it was is listed with the reason
(they were left without a word). The desktop dialog has PowerPoint's High fidelity and Use default resolution. The decode limits
(64 million pixels, 512 MiB) are marked as agreed.
Blind review (item 72): a picture in a placeholder (no box of its own) is compressed for the box its layout gives it (it was
compressed to 1–2 pixels); a selected group's pictures are compressed, and a selection with no picture is refused; sides
cropped in are deleted and sides cropped outward kept, as WordCraft does (a picture cropped both ways kept its cut); each picture
left as it was is listed with its true reason, repeats included; the answer's fields are WordCraft's (bytesBefore, bytesAfter,
deleteCropped) and it says when the pictures grew; High fidelity as PowerPoint writes it (32767) is High fidelity.

## Item 68 (2026-12-12): a table from another app pastes as a PowerPoint table

- **Paste of another app's HTML** (`crates/engine/src/cmd/html_table.rs`, `cmd/edit.rs`): a table in it (Excel's or GridCraft's copy
  or web page, Word's, a report) becomes a PowerPoint table in the deck's table style — PowerPoint's Use Destination Styles — its
  cells' text with bold, italic and underline, merged cells as merged. Paste Special Keep Source Formatting keeps the cells' fills,
  text colours, fonts, sizes, alignment and borders. The page's stylesheet applies (type, class, id, descendant and child selectors).
  A table past PowerPoint's 75 rows or columns is refused in words. HTML holding only text is pasted as its formatted text: `html`
  alone pasted nothing and answered null.
- **`path`**: Paste and Paste Special take a file holding what would be on the clipboard — a web page (.html) or a text file (.txt,
  .csv) — since the engines share no clipboard; another kind of file is refused naming the command for it. It is declared as a file
  the call reads (`whiq/files`), so the platform stages it.
- Paste with nothing on the clipboard is refused in words (it answered as if it had pasted).
- The rich clipboard dropped a fragment over 1 MB and left out paragraphs past 2,000 and runs past 10,000, without a word: gone.
- Only DeckCraft's own recovered files are listed.
- A pasted file is read whole, so one over this process's memory budget is refused in words before it is read.

Review fixes (blind review, item 68):
- Nested tables become their cell's text; spans are clamped and a `rowspan` to the rows left; a table past 75 rows or columns is
  refused before any grid is built. Row and table backgrounds are inherited by their cells (Keep Source); a page's background is not.
- CSS: the implied `<tbody>`, `!important`, quoted values, specificity, the `font` shorthand (size bounded as PowerPoint's 1–4,000 pt).
- A pasted file's text is decoded by its byte-order mark, else its `charset`, else UTF-8, else Windows-1252 (a non-UTF-8 page came in
  garbled); CRLF is normalised; a field sent as something other than a string is refused naming it; `.mht` is refused with the way.
- Paste Special in the app reads the system clipboard's HTML, so Keep Source Formatting is offered for another app's table.

## Item 78 (2026-12-14): a pasted table's size, as PowerPoint keeps it

- A pasted table's answer gives its box and says when it runs off the slide, and how to fit it (it gave rows and columns only, and a table
  twice the slide's height lay over the title without a word).
- A table's box is as tall as its rows are drawn, in inspect and in the shape (after an edit each changed table of the slide in hand has
  its box set to its rows): a box taller than the rows (a font made smaller) was named and not drawn.
- `shape.sizePosition` on a table scales its rows and columns from their drawn sizes, as dragging its frame does in PowerPoint, rows not
  below their text; the answer says when the text needs more than the height asked (the box changed and the rows kept their height).
  The MCP answer carries the engine's note (it was rebuilt without it).
- Distribute Rows shares the height the rows are drawn at (it shared their stored heights).
- A smaller font leaves a table's rows as they are, as in PowerPoint; the table is made shorter by its height.
- (review) A table given a width, a height or a scale whose text needs more height says so, and that it runs off the slide when it
  does; Distribute Rows names the rows whose text keeps them taller than the shared height.
- A save over an existing file says the rename once: `previous_files_renamed` and one `notice` (a warning said it a third time).
