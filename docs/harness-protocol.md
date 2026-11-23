# Harness protocol and UI read model

The Rust core owns transport decoding, normalized events, interaction encoding
and persistence. GPUI consumes `harness::model` and `repository::SessionView`;
it does not parse Codex, Claude Code, OpenCode or Pi wire JSON.

## Public boundaries

| API | Responsibility |
| --- | --- |
| `HarnessId::new`, `HarnessRegistry` | Stable provider IDs, registration and lookup |
| `Harness` | Capabilities, model discovery and implementation-owned `run` |
| `AgentRun::spawn`, `RunContext` | Event/command channels, cooperative cancellation, final settlement |
| `NormalizedEvent { scope, change }` | Provider-neutral updates; protocol version is `model::PROTOCOL_VERSION` |
| `InteractionResponse`, `AgentCommand::Interact` | UI responses independent of wire schemas |
| `ViewState::apply` | Shared deterministic reducer |
| `Repository::session_view` | Complete session snapshot, grouped by run, with cursor |
| `Repository::session_changes` | Paginated typed changes after a cursor |
| `SessionView::apply` | Apply incremental changes, rejecting cross-session data and ignoring redelivery |

`AgentEvent::Protocol` retains original frames for diagnostics, compatibility
and future provider extensions. It is not the UI contract. The old
`MessageUpsert`/`ToolCallUpsert` events and `Repository::messages` remain for the
existing app shell. New adapters emit `NormalizedEvent` through
`RunContext::emit`; they do not need to emit both representations. Core also
projects their root messages into owned conversation history, so a second turn
without native resume retains the previous assistant response.

## Display data

- **Messages:** ordered content blocks, role, stable key, state and final flag;
  append deltas and authoritative final snapshots use the same key. Text keeps
  structured citations. An optional phase distinguishes commentary, partial
  answers and final answers. A successful result that repeats previously
  streamed text marks the existing answer complete. Thinking retains
  signatures separately from visible text. Redacted thinking remains
  explicitly redacted.
- **Attachments:** image, audio, file/document and structured result blocks.
  Sources distinguish URL, local path, file ID, inline MIME/data, embedded text
  and nested document content. Resource data is descriptive; the adapter does
  not fetch URLs or open paths. Inline media bytes are excluded from textual
  history prompts. The UI still owns safe rendering/resource resolution.
- **Tools:** kind, name, typed JSON arguments, partial argument text, structured
  output blocks, stdout/stderr or merged output, command/cwd/process ID, exit
  code, timestamps, duration, progress and errors. Unknown information remains
  `None`; a combined-output stream is not invented as separate stdout/stderr.
  File reads, directory listings and searches share semantic kinds. A shell
  command with one classified action retains its command and output under
  that kind. Compound commands keep the command category.
- **File changes:** paths, move origin, change kind, unified diff and/or before
  and after content. Claude Edit/MultiEdit/Write preserve available contents;
  a Write call does not prove the path was newly created. Codex also exposes
  turn-level diffs and updated patches.
- **Tasks and agents:** stable task and agent IDs, parent and tool links, owner,
  dependency lists, background flag, status, descriptions, summary, progress,
  usage and output file. Root and child transcripts use separate scopes.
  Claude background-task notifications and TaskCreate/Get/List/Update tools
  populate the same model. Task-tool mutations apply only after successful
  results; TodoWrite and task tools also populate plans.
- **Plans:** entries, prose, explanation and final flag, including streamed plan
  prose. A partial prose update does not erase the step list.
- **Usage:** input/output/reasoning/cache-read/cache-write/total counts, cost,
  context window, output limit, model and duration. `UsageScope` explicitly
  distinguishes Message, LastRequest, Turn, Session and Model. Codex `last`
  is the latest request snapshot, not a turn sum. Missing counters are unknown;
  replacing a snapshot never adds its counts again. Different scopes overlap
  and must not be summed indiscriminately.
- **Other activity:** notices, hook progress/results, rate limits, compaction
  state/trigger/token counts/duration/error and active configuration.
- **Interactions:** pending/resolved/cancelled/interrupted state plus a typed
  question, permission, form or service description. Questions retain labels,
  descriptions, multiple-choice/free-text/secret flags. Forms describe nested
  properties/items, required fields, primitive types, choices, defaults and
  numeric/length bounds.
  Once the transport writes a form response, its display receipt records submitted
  fields by ID. Choices carry their display labels. Private fields and structured
  JSON inputs record only that an answer was supplied. Replay uses the original
  schema for field order and titles. Older receipts carry submission status alone.

Provider-specific callbacks, host authentication and arbitrary dialog kinds
are `Service` interactions for host integrations, not guessed user forms.
Unknown content is `Unsupported`. Form schemas with constraints outside the
supported declarative subset (for example `$ref`, non-enum alternatives, or regex patterns)
are explicitly marked `supported: false`; core rejects a generic form submit
rather than presenting a misleadingly valid action. Raw details remain in the
native log for a future core extension. These escape cases never require a
provider-specific JSON parser in a GPUI component.

## Ownership and lifecycle

A display entity belongs to a local run and a `Scope`. Session/agent/parent-tool
identifiers distinguish owners; message and turn identifiers describe events
within that owner. Reusing an item ID in another run or child agent does not
replace the first entity. Task `agent_id`/`tool_id` and message scope identifiers
provide links for a task tree and child transcript. `remote_session_id` records
the root continuation identity.

Messages and tools are cumulative snapshots except `TextDelta`. Final snapshots
replace partial streams. A tool-argument block ending starts execution; it does
not mean success. Citations/signatures survive block stops and final messages
which omit those metadata fields. An unfinished tool becomes stopped or
interrupted when its run settles, never implicitly successful.

`TurnCompleted` is a provider result. `Finished` is emitted after driver cleanup
and seals the repository run. Drivers return their final state through
`AgentRun::spawn`; they must not emit a second `Finished` themselves. Stop and a
closed event receiver must be observed by the driver (`RunContext::cancelled`
or `is_cancelled`) so it can close SDK sessions or reap subprocesses before
returning. Built-in stdio drivers reap the subprocess group. Waiting for a
request never implies approval.

Requests are keyed by opaque IDs. Numeric `1` and string `"1"` are different
Codex IDs. Requests can coexist and be answered out of order. Messages continue
flowing while requests are pending, including before a turn-start ACK.
Duplicate requests do not create duplicate waits. Invalid responses leave the
request pending; withdrawal rejects late responses. Busy notices do not erase
a pending interaction. The run returns to running after its last pending
interaction resolves.

## Interactions

UI code sends:

```rust,ignore
run.respond(AgentCommand::Interact {
    request_id: interaction.id.clone(),
    response: InteractionResponse::Answers(answers),
})?;
```

The other response variants are `Choice`, `Form` and `Cancel`. Choice IDs come
from the interaction's advertised choices. Core validates question identifiers,
option cardinality, available decisions, and supported form types/constraints
before the adapter builds the native reply. No provider branching is needed in
the UI. `AgentCommand::Reply` remains an explicit low-level escape hatch for
host integrations (dynamic tools, MCP, auth and provider-specific services).

Claude uses bidirectional stream-json and keeps stdin open. Its initialization
control response precedes the prompt. Codex's pump handles server requests even
before an outstanding client RPC is acknowledged. Existing CLI permission
settings are preserved; this is transport support, not a new approval layer.

## Snapshots, replay and recovery

`Repository::apply` atomically writes the source event, typed change,
materialized run view and relevant owned transcript updates. `prepare` records
the local user message and initial state in the same transaction as the run.
No sidecar JSON files or UI-owned persistent state are introduced.

```rust,ignore
let mut view = repository.session_view(session_id)?;
loop {
    let page = repository.session_changes(view.cursor, 128)?;
    for change in &page.changes {
        view.apply(change)?;
    }
    if !page.has_more { break; }
}
```

A snapshot and its cursor are read in one SQLite transaction. Pages are ordered
by committed sequence, bounded to 1–1000 records, and return `next` and
`has_more`. Cursors include the local session ID. Sequence gaps are valid;
other sessions share the database sequence. Apply pages in order, and retain
only the cursor actually consumed. Duplicate delivery is harmless.

Reopening interrupts active runs and outstanding interactions and records that
recovery in the same typed change stream. Late output cannot revive them.
Existing runs without a materialized view are projected once from their stored
events/messages, leaving the source log intact. This is covered by a regression
test. A resumed provider conversation starts a new local run, so repeated remote
item IDs do not overwrite an earlier turn.

## Adding OpenCode, Pi or another harness

1. Choose a stable lowercase ASCII ID (`a-z`, digits, `_`, `-`, 1–64 bytes) and
   implement `Harness`. Existing `codex`/`claude-code` serialized values remain
   unchanged. Override `display_name` and advertise actual capabilities.
2. Implement `run` with the transport/SDK that provider needs. `Harness` has no
   default Codex/Claude routing and no mandatory executable. Use
   `AgentRun::spawn` and `RunContext::emit` for normalized events.
3. Translate provider frames into the public model inside the adapter. Handle
   `AgentCommand::Interact` using its own native response schema. Emit a Session
   change when native continuation is available. Observe cancellation and clean
   up before returning the final run state.
4. Register an `Arc<dyn Harness>` in `HarnessRegistry`. Duplicate IDs are
   rejected. Registering a new harness does not modify any display-model,
   repository, reducer or UI provider switch.
5. Add contract tests for its event mapping, final snapshots, ownership,
   interactions, cancellation and resume/history behavior.

`third_party_sdk_registers_runs_answers_and_persists_without_provider_switches`
in `harness_views.rs` exercises these steps with an in-process mock SDK: a new
ID registers, asks a question, consumes a generic response, stores its answer,
settles once, and preserves that answer in the next turn's replay prompt.
**Real OpenCode and Pi drivers are not implemented by this change.**

## Baselines and verification

The native inventory is
[`event-inventory.json`](../crates/fastvibe-core/tests/fixtures/event-inventory.json):
Codex CLI 0.169.0 (88 notifications, 11 server requests, 19 item variants) and
Claude Code 2.1.326 / Agent SDK 0.3.326 (44 message discriminants). Codex types
were generated with `codex app-server generate-ts --experimental`; Claude types
come from the official `@anthropic-ai/claude-agent-sdk@0.3.326` package
(`sdk.d.ts`, `sdk-tools.d.ts`). See the
[official Claude SDK reference](https://code.claude.com/docs/en/agent-sdk/typescript).
Unknown native events/fields are still preserved. This is coverage of a pinned
public transport surface, not a promise to implement every future CLI feature.

```sh
cargo test -p fastvibe-core
cargo clippy -p fastvibe-core --all-targets -- -D warnings
cargo fmt -p fastvibe-core -- --check
cargo check -p fastvibe-app
```

Tests cover native routing, structured fields, tools/media, citations/signatures,
child ownership, tasks/plans, usage scopes, interaction validation, subprocess
control, malformed output/EOF, stop, snapshot-plus-page equivalence, duplicate
pages, history isolation, recovery, old-log projection and third-party SDK
registration. Unix stdio tests use a deterministic Python 3 peer, with no model
account, network or paid inference. These tests do not exercise GUI behavior. See [GPUI application integration](gpui-application.md) for the desktop consumer, its controller tests and manual acceptance checklist.
