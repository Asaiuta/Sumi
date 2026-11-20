# Scoped commit plan

Proposed work commit: `feat(mcp): add bounded optional local playback control`

Whole owned source files:

- apps/desktop-gpui/src/mcp/{mod,http,tools,secret,config,tests}.rs
- apps/desktop-gpui/src/settings/ai.rs
- crates/lyne-app/src/app_database/control_query.rs
- crates/lyne-app/src/application/library/control.rs
- apps/desktop-gpui/src/text_input.rs (only the suffix helper differs)
- AGENTS.md is explicitly excluded by the owner's submission instruction; keep
  its filesystem boundary as a local edit.

Shared files: stage MCP hunks only, never whole-file snapshots:

- apps/desktop-gpui/Cargo.toml: rmcp/hyper/body/bytes/subtle/tokio-util/toml_edit,
  required Tokio features and Win32_Security_Cryptography.
- Cargo.lock: rmcp and its new transitive packages, desktop MCP dependencies,
  hyper httpdate and schemars chrono; disambiguate pastey 0.1.1/0.2.3. Exclude
  ICU downgrade, list collation and recognition/time-stretch dependencies.
- main.rs: mod mcp.
- client.rs: Mcp field, constructor, shutdown signal and joined shutdown.
- runtime.rs: actual profile-directory capture and client.mcp.open.
- settings/mod.rs: Ai entity, SettingRow::block, refresh/suspend, category 7,
  config modal child and parent modal's topmost condition. Retain other tasks'
  cache and hotkey conditions in the worktree without staging them.
- settings/navigation.rs: enable category 7 on Windows.
- app_database.rs: control_query and ControlTrack export.
- application/library.rs: mod control (not playlist movement).
- reference/coverage.json: settings MCP behavior and settings-ai-mcp surface only.
- backend quality-guidelines.md: filesystem-boundary paragraph only.
- json_store.rs: bounded optional reader reused by the encrypted MCP settings.
- integration.rs: expose eventually and extract reusable silent WAV helper;
  exclude the parallel cache-clear scenario.

Documentation/evidence to add explicitly (many paths are ignored):

- backend/mcp-control.md. The shared, ignored backend index already links the
  guide locally; do not import unrelated untracked index entries in this commit.
- Current MCP task PRD, design, implement and task metadata.
- research/execution-20261120.md, completion-20261120.md, source-manifest.json,
  capture_mcp.py, sdk-client.mjs and this plan.
- Text test logs and final native receipt/evidence/sdk/navigation/write-audit and
  child exit receipts. Do not add fixture profiles, private keys, generated audio,
  screenshots containing temporary keys, node_modules, Cargo output or caches.

Other dirty paths belong to parallel work and are excluded. The four list files
received equivalent lint cleanup only (cloud/view.rs, liked/view.rs,
list_actions.rs, local_actions.rs); leave these with their owning feature commit,
especially because the latter two are entirely new parallel files.

Before staging, re-read the live index and compare source-manifest.json; another
session may commit or edit shared files. No amend, reset, full-tree add or push.
Trellis archive/journal bookkeeping follows the work commit, never precedes it.
