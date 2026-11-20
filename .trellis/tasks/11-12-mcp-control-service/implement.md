# MCP implementation and acceptance

2026-11-20: user approved the original PRD scope; inline implementation owns only
MCP modules and minimal registration hunks in shared files. Preserve parallel work.

Owner correction: do not operate on other drives. All subsequent build targets,
temporary directories and acceptance evidence stay under `D:\AI\AudioPlayer`.
Follow the repository-root AGENTS.md boundary; disk pressure is not an exception.

- [x] Inspect active session bindings and existing/reference source.
- [x] Confirm original PRD scope and document reference extensions.
- [x] Select official SDK; freeze protocol/resource/lifecycle design.
- [x] Activate existing task and read applicable guidelines.
- [x] Implement bounded local query and opaque catalog identity.
- [x] Implement typed tool adapter, audit and joined optional listener.
- [x] Implement independent encrypted settings/key and default-off behavior.
- [x] Wire AI settings, Next-shaped status/config surfaces and explicit injection.
- [x] Run regression tests and fix failures.
- [x] Verify official MCP client against the actual endpoint.
- [x] Review native UI against project-local installed SPlayer-Next captures; record DPI limits.
- [x] Measure disabled/enabled-idle resources and release on disable/quit; retain host-contention limits.
- [x] Run native full check/integration and full strict Clippy.
- [x] Review code/spec consistency, document limits, update coverage/PRD.
- [x] Record completion evidence and mark task completed after all required checks pass.

Commands: cargo test -p lyne-app --release --locked control_query;
cargo test -p lyne-desktop-gpui --release --locked mcp::;
cargo test -p lyne-desktop-gpui --release --locked mcp:: -- --ignored --test-threads=1;
pwsh -NoProfile -File scripts/build-desktop.ps1 -Check;
cmd /c apps/desktop-gpui/scripts/build.cmd integration.

Rollback: disable MCP and join owner; revert only MCP-owned hunks/files. Never
reset the working tree, restore third-party client files wholesale, or remove
other sessions' changes. Real agent configurations are not test fixtures.
