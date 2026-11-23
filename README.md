# FastVibe GPUI

FastVibe is being rebuilt as a native GPUI desktop client. The new desktop shell
and its reusable runtime live in the Rust workspace under `crates/`.

## Workspace

- `crates/fastvibe-app` — GPUI desktop application and UI shell.
- `crates/fastvibe-core` — projects, sessions, transcripts, harnesses, and model
  selection logic shared by the desktop app.

## Development

```bash
cargo dev
cargo check -p fastvibe-app
cargo test --workspace
```

The optional accelerated GPUI backend can be checked with:

```bash
cargo check -p fastvibe-app --features gpui-fast
```

Inline audio and video use AVFoundation on macOS. On Linux, install the
libmpv runtime providing `libmpv.so.2` (Debian package `libmpv2`). On
Windows, place `libmpv-2.dll` or `mpv-2.dll` with its dependencies beside the
FastVibe executable. The `mpv-playback` Cargo feature selects the same
software decoder on macOS when libmpv 2 is installed.

The application stores its local development database under
`$FASTVIBE_DATA_DIR/fastvibe.db`, or under `~/.fastvibe-app/fastvibe.db` when
that variable is not set.

## Harness protocol

See [Harness event protocol](docs/harness-protocol.md) for the Codex / Claude Code
event inventory, structured UI snapshots, generic interaction contract, and
OpenCode/Pi harness extension interface.

## Desktop integration

See [GPUI application integration](docs/gpui-application.md) for project/session
flows, generic harness controls, live transcript and interaction rendering,
regression coverage, and the remaining manual acceptance checks.
