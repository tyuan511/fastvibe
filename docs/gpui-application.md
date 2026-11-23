# GPUI application integration

The desktop now drives the generic harness protocol through
`fastvibe-app::controller::Controller`. GPUI owns components and input entities;
each pane has its own selected session and cursor. The window shares the registry,
model catalog, repository data and active runs across panes. It contains no native
Codex/Claude payload parsing and can run any registered `Harness`.

## Available flows

- Add a project through the native folder picker. Core canonicalizes and
  deduplicates paths. Select projects, expand/collapse their session trees,
  create/select sessions, search, rename, archive and restore catalog entries.
  Pin sessions to keep them in the sidebar’s pinned section; the setting persists
  across restarts and archive/restore.
- Each session has its own persisted draft. A new session inherits the selected
  session's harness/model/thinking/configuration. Switching project/session
  restores that session's composer and transcript without stopping other runs.
- Split from the chat header or the sidebar session menu. Drag a title or a
  sidebar session to a pane edge to split, or to its center to swap panes or
  open the session there. Drag a divider to resize. Up to nine panes retain
  their positions, relative sizes and selections in SQLite. Smaller windows
  show the panes that fit and give the focused pane priority.
- Cmd/Ctrl+1…9 focuses a pane. Ctrl+backtick toggles its terminal. Cmd/Ctrl+W
  closes a focused terminal first, then a split pane, or leaves a single chat.
  PTYs are scoped to their session and stay alive when its pane closes.
- The composer footer selects a local working directory, project and Git branch.
  Its context meter opens the last request's window occupancy and remaining capacity.
  The session footer aggregates reported tokens and cost across turns. Quota bars
  show the latest unexpired limits, with their reset times when provided.
  The branch control opens the working tree status, upstream counts, changed
  files and recent commits. Click a commit to inspect its recorded patch.
  Option/Alt-click opens branch search directly. Fetch, fast-forward pull and
  push operate on the displayed repository.
- The changes panel can commit selected paths or discard a single file after
  confirmation. A commit includes the selected working copies and preserves
  unrelated staged changes. If its subsequent push fails, the dialog can
  retry the push using the captured branch and destination.
- Add files with the plus menu or Cmd/Ctrl+U, pick folders, drop files onto the
  chat, or paste images from the clipboard. Pasting more than 10,000 UTF-16
  code units creates a text attachment with a full-text preview and an action
  to return it to the editor. A draft can contain up to 20 attachments.
  Images and pasted text persist in SQLite. Files and directories retain
  their local paths. Attachment-only messages can be sent. Sent attachments
  appear above the user prompt and open from both the transcript and a fork.
- Harness choices come from `HarnessRegistry`; models and thinking levels come
  from the driver's catalog. Failed live discovery retains fallback models and
  displays the error. `default` remains usable without live discovery.
- Generic model options support select, boolean, text and integer fields. Options
  persist per session, reset when harness/model changes and reach
  `AgentRequest.config`; omitted options use catalog defaults. Running sessions
  cannot change selection/configuration.
- Up on the first visual line recalls a sent prompt. Down on the last line moves
  toward newer prompts. Escape restores the draft. Editing a recalled prompt
  makes it the current draft. Sent text supports Markdown and a disclosure for long prompts.
- Enter sends an idle draft. During a turn it queues the draft and its attachments.
  Cmd/Ctrl+Enter or the send button’s follow-up menu can deliver input to the
  current turn. The queued card becomes a user message when the driver confirms
  receipt. A successful turn starts the next queued item. Stopping, connection
  loss and restarting the app leave pending items available for review.
  Each chat owns its queue and draft across panes.
- Messages render Markdown, citations, collapsible thinking, structured content,
  attachment metadata and inline raster images. Tools show arguments, commands,
  stdout/stderr, exit codes, progress, errors and file changes. Plans, child
  tasks and tools share the same execution steps across adapters. Completed turns
  collect reported edits in a single file review below the answer. Opening a file
  there shows the patch recorded in that turn. Context usage follows reported
  request and window totals. The activity inspector includes every recorded
  event and offers its original data on explicit expansion.
- A reported commentary phase folds into the work before the answer. Reported
  partial answers stay visible and reply copy prefers the explicit final answer.
  Stored conversations recover those phases from their original events.
  Classified file reads, directory listings and searches have consistent titles
  and icons across adapters. Code blocks support syntax highlighting, line
  numbers, wrapping and copying the full source while folded. The table footer
  can copy Markdown or save CSV.
- Cmd/Ctrl+F finds messages in the focused pane, including completed commentary
  within collapsed steps. Enter and Shift+Enter navigate the latest 500 matching
  messages. A rail in the left margin follows the reading position and opens a
  list of user prompts with per-turn search counts. Its titles use the first line
  of each prompt or the names of its attachments.
- Fenced SVG, standalone SVG elements and Mermaid diagrams have native preview
  and source controls. SVG exports preserve the submitted element or fence contents.
  Display math and math fences use numbered
  blocks with LaTeX copy. Inline math uses double dollar signs. Single dollar
  signs in prices remain literal. A formula that is changing can keep its last
  valid drawing until the replacement is ready.
- Hovering or focusing a completed reply reveals its copy and fork actions.
  Reply copy includes the final Markdown after the last work step. Failed turns
  can resend the original input and attachments, and interrupted turns can
  continue while preserving the current draft. Recorded times and reported token
  counts supply the footer and live status.
- Questions support single/multiple choices, free text and masked secret fields.
  Permission/dialog actions use only protocol-supplied choices. Forms validate
  enums, types, bounds and nested objects/arrays (entered as JSON) before sending.
  Requests stay pending until backend acknowledgement; a run/request pair can
  only send one outstanding response. Unsupported forms can be cancelled;
  service requests explicitly require a dedicated handler and remain stoppable.

## Persistence, streaming and ownership

`Repository::open` recovers interrupted runs and is called once at application
startup. It must **not** be called when dispatching a newly prepared run. GPUI's
window owns the receiver for each run, even after its initiating pane closes.
Bursts update visible snapshots in batches while each event is journaled in order.
An unexpected EOF produces a persisted failed run.

The selected view starts from an atomic `session_view`. Past normalized changes
are read only to recover the interleaving of different display categories. Their
text deltas are never reapplied to the snapshot. Live changes advance the cursor
and update the selected view once. Stream events persist even for background
sessions, and never change the active selection. Scoped identities keep child
messages with reused IDs distinct.

The message scroller virtualizes rows and follows the tail until the user scrolls
up. Expanded details trigger remeasurement. Interaction drafts are keyed by
`(run_id, request_id)`, retained when switching away, and discarded after
resolution/settlement. They are not stored in settings or transcripts.

## Content boundaries and current limits

Markdown cannot silently load remote or local images: images become explicit
links and raw HTML is escaped. Clicked links are restricted to HTTP/HTTPS without
embedded credentials. Typed local attachments can be revealed deliberately in
the file manager. Inline PNG/JPEG/WebP/GIF images are decoded with a size cap;
opaque signatures and base64 payloads are never printed as message text.
Audio and non-image inline attachments currently have metadata cards, without a
native player. External driver resource IDs need a driver resource-resolution API. Native
service/auth callbacks still need host-specific handlers; the UI does not
invent consent or resolve them automatically. Real OpenCode/Pi drivers are not
included; the tests exercise independent SDK registration.

## Verification

```sh
cargo test --workspace
cargo clippy -p fastvibe-app -p fastvibe-core --all-targets -- -D warnings
cargo fmt --all -- --check
cargo check -p fastvibe-app
cargo dev --help
```

Application tests use a deterministic in-process SDK and temporary SQLite
repositories. They cover project/session/draft lifecycle, simultaneous background
sessions, streaming and snapshot reload, scoped ordering, model configuration,
question responses, stop/EOF/recovery, archive/restore, form validation and
content boundaries. Core tests cover the native adapters and stdio transports.
No Computer Use, screenshots or GUI automation are used.

Manual acceptance still required: run `cargo dev`, choose/cancel a folder picker,
create two sessions, change harness/model/thinking, type multiline text and send
with keyboard/button, switch sessions during streaming, answer a request, stop a
run, scroll up and return to latest, expand tools/diffs, and restart the app to
check restored history/drafts. Paste or drop an image, send it without text,
then open its thumbnail in the saved turn. Confirm a pasted long text can
return to the composer. Also inspect narrow-window layout, native traffic
lights, keyboard focus and inline images. Real model inference requires an
installed and authenticated Codex/Claude CLI and is not covered by mock tests.
In a disposable Git project, open the branch status, filter with the keyboard,
inspect a historic patch, and open the commit and discard dialogs. Compare a
long code block and table at narrow and wide pane widths, including text
selection, scrolling and the native CSV save dialog.
