# Journal - Asaiuta (Part 1)

> AI development session journal
> Started: 2026-06-03

---



## Session 1: Streaming first-buffer playback kernel

**Date**: 2026-06-03
**Task**: Streaming first-buffer playback kernel
**Branch**: `master`

### Summary

Implemented memory-bounded streaming playback, seek/recovery diagnostics, and stable CPAL recovery parking; validated with cargo check/tests and real FLAC stress evidence.

### Main Changes

- Added `crates/audio-engine-core` as the internal package boundary for decoder, DSP processor, pipeline, and shared core helpers.
- Kept playback control, server routes, app database, WebDAV/NetEase, settings persistence, and runtime path ownership in the root `audio_engine` crate.
- Updated backend directory structure docs and archived the Trellis task after the code commits landed.

### Git Commits

| Hash | Message |
|------|---------|
| `1f9f04d` | (see git log) |

### Testing

- [OK] `cargo test -p audio-engine-core --lib`
- [OK] `cargo check --bin audio_server`
- [OK] `cargo test player::callback --lib`
- [OK] focused rustfmt checks

### Status

[OK] **Completed**

### Next Steps

- None - task complete


## Session 2: Extract audio engine core crate

**Date**: 2026-06-10
**Task**: Extract audio engine core crate
**Branch**: `master`

### Summary

Extracted reusable decoder, DSP, pipeline and core helpers into crates/audio-engine-core; kept app/server concerns in the root crate; validated core tests and audio_server checks.

### Main Changes

- Removed root runtime dependencies that are now owned by `crates/audio-engine-core`: `symphonia`, `soxr`, `rayon`, and `atomic_float`.
- Moved root bench-only direct dependencies `rustfft` and `ebur128` to `[dev-dependencies]`.
- Removed root SoXR build metadata, root build dependencies, and the delegating root `build.rs`.
- Updated backend directory-structure guidance so build-script ownership matches the package boundary.

### Git Commits

| Hash | Message |
|------|---------|
| `91a4707` | (see git log) |
| `aa5b846` | (see git log) |

### Testing

- [OK] `cargo check --bin audio_server`
- [OK] `cargo test -p audio-engine-core --lib` (152 passed)
- [OK] `cargo check --bench audio_convolver_perf --bench audio_quality_measurements`
- [OK] `F:\Python\python.exe .\.trellis\scripts\task.py validate 06-10-audio-engine-core-dependency-ownership`

### Status

[OK] **Completed**

### Next Steps

- None - task complete


## Session 3: Tighten audio engine core dependency ownership

**Date**: 2026-06-10
**Task**: Tighten audio engine core dependency ownership
**Branch**: `master`

### Summary

Removed root runtime/build dependencies now owned by audio-engine-core, kept bench-only deps as dev-dependencies, and synced the Trellis boundary docs.

### Main Changes

- Added `audio-engine-core` Cargo publication metadata: AGPL-3.0-only license, repository/homepage/docs links, README, keywords, and categories.
- Added a crate-specific README covering scope, non-scope, SoXR setup, a small decode/loudness example, realtime notes, and license.
- Replaced rustdoc links to private processor modules with links to public exported processor types.
- Recorded and archived the Trellis release-prep task.

### Git Commits

| Hash | Message |
|------|---------|
| `75058c3` | (see git log) |
| `a84936e` | (see git log) |

### Testing

- [OK] `cargo check -p audio-engine-core`
- [OK] `cargo fmt -p audio-engine-core --check`
- [OK] `cargo doc -p audio-engine-core --no-deps`
- [OK] `cargo test -p audio-engine-core --lib` (152 passed)
- [OK] `cargo package -p audio-engine-core --allow-dirty --list`
- [OK] `cargo package -p audio-engine-core --allow-dirty`
- [OK] `cargo publish -p audio-engine-core --dry-run --allow-dirty`

### Status

[OK] **Completed**

### Next Steps

- None - task complete


## Session 4: Prepare audio-engine-core packaging

**Date**: 2026-06-11
**Task**: Prepare audio-engine-core packaging
**Branch**: `master`

### Summary

Added audio-engine-core publication metadata and crate README, fixed rustdoc links, and verified package/publish dry-run.

### Main Changes

(Add details)

### Git Commits

| Hash | Message |
|------|---------|
| `388cdde` | (see git log) |
| `3e559e3` | (see git log) |

### Testing

- [OK] (Add test results)

### Status

[OK] **Completed**

### Next Steps

- None - task complete


## Session 5: frontend-security

**Date**: 2026-07-02
**Task**: frontend-security
**Branch**: `feat/desktop-lyric`

### Summary

CSP+sidecar-media-file-delete

### Main Changes

(Add details)

### Git Commits

| Hash | Message |
|------|---------|
| `9b242c8` | (see git log) |

### Testing

- [OK] (Add test results)

### Status

[OK] **Completed**

### Next Steps

- None - task complete

## Session 6: desktop-lyric joint commit

**Date**: 2026-07-04
**Task**: 06-30-system-lyrics-smtc (phase 2) + 07-02-frontend-lyric-fixes
**Branch**: `feat/desktop-lyric`

### Summary

Landed the parked desktop-lyric overlay work as the planned joint commit and closed 07-02-frontend-lyric-fixes.

### Main Changes

- Joint commit `9ba3dcf`: 22 files (+1878/-33) — overlay window (desktop_lyric.rs, capabilities), standalone DesktopLyricApp, useDesktopLyricBridge, settings/i18n, plus all five review fixes (zombie-overlay Destroyed hook, per-frame tick on()+untrack, marquee hoist + rAF idle, monitor clamp, is_open seeding)
- File split audit: excluded parked online/MV work (useNavigationController, HistoryPage, features/online/*), backend src/*, Trellis tooling, junk (docs/test.md, src.zip.backup)
- Spec update: on()+untrack event-emission pattern, Tauri overlay lifecycle contracts, anti-pattern row -> .trellis/spec/frontend/index.md
- 07-02-frontend-lyric-fixes -> completed (commit 9ba3dcf); smtc implement.md warning replaced with committed note

### Git Commits

| Hash | Message |
|------|---------|
| `9ba3dcf` | feat(desktop-lyric): SPlayer-style lyric overlay + lifecycle/perf fixes |

### Testing

- [OK] frontend typecheck green
- [OK] 265/265 unit tests pass
- [OK] src-tauri cargo check clean

### Status

[OK] **Joint commit landed; frontend-lyric-fixes complete; smtc stays in_progress**

### Next Steps

- smtc phase 1: SMTC M1.0 souvlaki spike (data source = bridge push per design.md §3), then M1.1-M1.4
- M3.0 taskbar feasibility research remains

## Session 7: SMTC phase 1 + taskbar feasibility research

**Date**: 2026-07-04
**Task**: 06-30-system-lyrics-smtc (phase 1 + M3.0)
**Branch**: `feat/desktop-lyric`

### Summary

Implemented, checked, and committed Windows SMTC integration (souvlaki, bridge-push model); completed the M3.0 taskbar-lyric feasibility study with a conditional-GO verdict.

### Main Changes

- Commit `93a56c8`: 16 files (+1127/-37) — src-tauri/src/smtc.rs (worker-thread-owned MediaControls, mpsc-driven, shutdown() join; 6 cargo tests), useSmtcBridge.ts (4 effects: registration-follows-setting, metadata on(identity-memo,{defer}), play/pause transition, 5s gated timeline), smtcPolicy.ts pure helpers (15 node tests), smtcEnabled setting (GeneralSection + search catalog), removed stale smtcOpen WIP placeholder from NetworkSection
- Cover contract: SMTC fetches thumbnails headerless -> local URLs keep getCoverArtUrl's ?token= query; normalizeSmtcCoverUrl drops webview-relative fallbacks
- Media keys: souvlaki callback -> emit_to("main","smtc:control",{action,positionSec?}) -> existing playback handlers (seek = absolute seconds)
- Spec update: "System media integration (SMTC)" section (5 contracts) -> .trellis/spec/frontend/index.md
- M3.0 research (retry after a 429-killed first dispatch, empty research/ confirmed): research/m3.0-taskbar-lyric-feasibility.md (249 lines) — SPlayer SetParents its lyric window INTO Shell_TrayWnd (not an overlay); its native layer is already windows-rs Rust (~1693 LOC behind NAPI) so porting into src-tauri deletes the NAPI layer; verdict conditional GO, 9-13 person-days full / 2-3 floating fallback, gated on a 1-day WebView2+SetParent PoC

### Git Commits

| Hash | Message |
|------|---------|
| `93a56c8` | feat(smtc): Windows system media controls via souvlaki |

### Testing

- [OK] frontend typecheck green
- [OK] 280/280 unit tests pass (incl. 15 new smtcPolicy)
- [OK] src-tauri cargo check zero warnings; cargo test smtc 6/6
- [PENDING] Windows media flyout visual smoke test (needs interactive app run — user gate)

### Status

[OK] **Phase 1 committed; M3.0 research complete; task stays in_progress pending manual e2e (phase 4)**

### Next Steps

- User: run the app, verify Windows media flyout (track+cover shown, media keys work)
- Phase 4 wrap: full build + manual e2e (SMTC + overlay) + cross-platform compile check, then finish-work/archive
- M3.1 taskbar implementation: separate task after approval, first gate = 1-day SetParent PoC



## Session 8: Remaining online detail route independence

**Date**: 2026-07-05
**Task**: Remaining online detail route independence
**Branch**: `feat/desktop-lyric`

### Summary

Isolated daily songs, artist, video/MV, and radio detail pages as standalone online routes; validated typecheck, tests, build, and screenshot probe.

### Main Changes

(Add details)

### Git Commits

| Hash | Message |
|------|---------|
| `f8c3b91` | (see git log) |

### Testing

- [OK] (Add test results)

### Status

[OK] **Completed**

### Next Steps

- None - task complete


## Session 9: Content page cleanup

**Date**: 2026-07-05
**Task**: Content page cleanup
**Branch**: `feat/desktop-lyric`

### Summary

Removed content-page account/debug surfaces, hid Discover MV tab, normalized legacy Discover tab state, and verified with typecheck/tests/build/Playwright.

### Main Changes

(Add details)

### Git Commits

| Hash | Message |
|------|---------|
| `671d050` | (see git log) |

### Testing

- [OK] (Add test results)

### Status

[OK] **Completed**

### Next Steps

- None - task complete


## Session 10: SPlayer UI parity Trellis progress correction

**Date**: 2026-07-09
**Task**: `07-04-splayer-ui-parity`
**Branch**: `feat/desktop-lyric`

### Summary

Updated Trellis to match actual UI parity progress. The parent task is now `in_progress` instead of stale `planning`; visual audit remains `in_progress` because S1 detail/player/streaming gaps and motion evidence are still open.

### Evidence

- `output/playwright/discover-neutral-hover/results.json`
- `output/playwright/discover-neutral-hover/01-playlists-hover.png`
- `output/playwright/discover-neutral-hover/02-category-modal-hover.png`
- `output/playwright/discover-neutral-hover/03-new-filter-active-hover.png`
- `output/playwright/discover-neutral-hover/04-toplist-hover.png`

### Status

[OK] **Trellis markers caught up to current discover control evidence; task not complete**

### Next Steps

- Continue S1 detail pages
- Capture active player/queue/full-player evidence
- Capture route/card/full-player motion evidence


## Session 11: Complete streaming playback pipeline v2

**Date**: 2026-07-12
**Task**: `07-02-streaming-playback-pipeline-v2`
**Branch**: `feat/desktop-lyric`

### Summary

Replaced the legacy streaming transport with a persistent preallocated PCM window, completed resident and source seek behavior, finalized Ready/EOF and duration publication, and archived the task with environment-specific residual gates documented.

### Main Changes

- Added the absolute-frame PCM window, exact decoded-memory ledger, persistent producer/decoder/source session, and nested v2 diagnostics.
- Added O(1) forward/backward resident seek and persistent out-of-window source seek with latest-wins control.
- Removed the old chunk queue, retention ring, replay prefix, queue renderer, memory promotion, deferred seek path, and legacy diagnostics/tests.
- Corrected task acceptance markers and recorded the Windows benchmark/runtime and output-device limitations without weakening the single-transport design.

### Git Commits

| Hash | Message |
|------|---------|
| `6dc2e9b` | feat(player): replace streaming transport with pcm window |
| `f5336db` | test(player): cover streaming session duration |

### Testing

- [OK] `cargo fmt --all -- --check`, `cargo check --lib --benches`, `cargo test --lib`, and `cargo test`
- [OK] `cargo clippy --workspace --all-targets` (warnings remain; strict `-D warnings` is repository-wide residual work)
- [OK] PCM-window and resident-seek enforcement benchmarks, including zero post-warmup v2 allocations
- [OK] Native 48 kHz CPAL and Electron real-file playback latency gates

### Status

[OK] **Completed and archived**

### Next Steps

- Track the strict workspace warning cleanup, isolated Cargo benchmark DLL launch, and repeated 44.1 -> 48 kHz device fallback stall outside this completed task.


## Session 12: Discover route performance root-cause follow-up

**Date**: 2026-07-23
**Task**: `07-12-frontend-tauri-performance-trace`
**Branch**: `feat/desktop-lyric`

### Summary

Removed the false playlists branch when Discover restores the persisted
toplists tab, then reused the existing session cache for public Discover
categories and toplists across route remounts. No visual or motion parameters
changed.

### Evidence

- Wrong initial playlists request removed; renderer bytes fell from 80,141 to
  38,248 in the directional trace comparison.
- Controlled remount requests fell from four to two: only the first load
  fetched categories and toplists; two later remounts added no requests.
- Cache-hit trace contained no Discover backend Fetch and only 144 bytes of
  renderer-visible SMTC IPC.
- Residual `66.971 ms` renderer task remains attributable to keyed content
  mount plus style/layout/paint, not the eliminated network work.
- Full record: `research/tauri-perf/discover-route-optimization-20260723.md`.

### Testing

- [OK] Frontend focused tests: 501 passed
- [OK] `npm run typecheck`
- [OK] `npm run build`
- [OK] Probe unit tests: 18 passed
- [OK] Probe syntax: 8 Node modules and 2 PowerShell scripts passed
- [OK] Discover artifact audit: 53 files, 0 sensitive hits, 0 read errors
- [OK] Real Tauri cache-hit route screenshot and endpoint audit

### Status

[OK] **Network/remount lifetime hotspot fixed; residual visual mount cost kept open**

### Next Steps

- Do not trade card count, motion, or layout fidelity for the residual mount
  task without a repeatable, pixel-equivalent candidate.
- Run the full task quality gate before proposing a commit.


## Session 13: Bench gate contract implemented and archived

**Date**: 2026-08-08
**Task**: Bench gate contract implemented and archived
**Branch**: `feat/desktop-lyric`

### Summary

Completed 08-07-realtime-benchmark-gate-contract (PERF-001+PERF-004): shared src/bench_gate.rs with report/--check/--gate + --gate-self-test, machine-readable gate-specs for 4 canonical benches, Lyne summary.pass folding stability/control sub-gates with failure_reasons + pipeline matrix guard, docs/spec updated. Verified: cargo test 387, frontend 520, lyne-subgates 5/5, all bench gates green. Archived realtime-benchmark-gate-contract, 07-15-audio-settings-single-writer, 07-18-fix-orphaned-local-library-media.

### Main Changes

- Added the account-bound serial upload queue, streamed file preparation and transfer, cancellation, retry, and capacity checks.
- Added the purpose-scoped HTTPS transfer policy and native cloud upload picker/dialog with localized status rows.
- Recorded the upload boundaries in backend spec and updated cloud route coverage.

### Git Commits

| Hash | Message |
|------|---------|
| `60d1f34` | (see git log) |

### Testing

- Existing Release fixture acceptance passed 5 tests with 0 failures. It covered full upload, instant import/business errors, account changes, and cancellation.
- Started the existing Release desktop binary with an isolated profile and captured the logged-out cloud page with background `PrintWindow` while the game remained foreground.
- `git diff --check` passed and `coverage.json` parsed successfully. No test or build was rerun during this acceptance turn.
- Real upstream protocol traffic and the authenticated upload dialog runtime were not exercised.

### Status

[OK] **Completed**

### Next Steps

- None - task complete


## Session 14: Performance artifact provenance implemented and archived

**Date**: 2026-08-08
**Task**: Performance artifact provenance implemented and archived
**Branch**: `feat/desktop-lyric`

### Summary

PERF-005: shared provenance blocks. Rust src/bench_provenance.rs (collect + compare, 9 tests) wired into audio_callback_output_path_perf + pcm_window_perf JSON (additive, schema stable). Node provenance-utils.cjs mirror with attachReportProvenance (idempotent) + CRLF-normalized porcelain matching Rust cross-family fingerprints; 8 tests incl. redaction + temp-repo clean/dirty. All 10 report writers attach provenance; restart-tauri-cdp.ps1 merges --emit-git-fields into launch-meta. Spec PERF-005 contract + docs artifact identity. Suites: cargo 396, npm 539, typecheck, clippy clean for new code.

### Main Changes

- Detailed change bullets were not supplied; see the summary above.

### Git Commits

| Hash | Message |
|------|---------|
| `c0c64a8` | (see git log) |

### Testing

- Validation was not recorded for this session.

### Status

[OK] **Completed**

### Next Steps

- None - task complete


## Session 15: Source-seek benchmark hardened with gate contract (PERF-002)

**Date**: 2026-08-08
**Task**: Source-seek benchmark hardened with gate contract (PERF-002)
**Branch**: `feat/desktop-lyric`

### Summary

Session summary was not supplied.

### Main Changes

- Detailed change bullets were not supplied; see the summary above.

### Git Commits

| Hash | Message |
|------|---------|
| `18beb4d` | (see git log) |

### Testing

- Validation was not recorded for this session.

### Status

[OK] **Completed**

### Next Steps

- None - task complete

---

## 2026-08-08 — Task metadata archive-integrity repair (08-08-task-metadata-archive-integrity)

### Problem

- Three archived performance tasks (08-07-performance-artifact-provenance, 08-07-realtime-benchmark-gate-contract, 08-07-source-seek-benchmark-hardening) archived with all PRD acceptance boxes unchecked despite completed validation evidence.
- `task.py validate` failed on `08-07-performance-artifact-provenance/implement.jsonl:4`: it referenced `.trellis/research/archive/2026-08/08-07-realtime-benchmark-gate-contract/design.md`, which moved to archive when the sibling task was archived.
- Full-repo scan found 17 dangling JSONL references across 6 archived tasks (self- and sibling-references), all caused by `task.py archive` moving directories without rewriting manifests; 19 more legacy archived tasks had no per-criterion acceptance evidence at all.

### Fix

- Checked PRD boxes with evidence: 3 performance tasks (all criteria, mapping to validation-evidence.md), 07-18-fix-orphaned-local-library-media (9/10; the frontend-empty-state criterion left unchecked with an explicit note — no archived evidence).
- Rewrote all 17 dangling JSONL references to their archive locations (lossless; all targets verified to exist).
- Added honest "归档一致性注记 (2026-08-08)" notes to 19 legacy archived PRDs whose boxes remain unchecked (no evidence → no fabricated acceptance).
- Hardened `task.py`:
  - `validate` (common/task_context.py): archive-aware resolution — `.trellis/tasks/<name>/...` missing → resolves through `archive/<YYYY-MM>/<name>/...`, prints "resolved via archive".
  - `archive` (common/task_store.py): after the move, rewrites all JSONL entries pointing at the old active-task path to the archive path (staged in the same archive commit), and warns on unchecked PRD acceptance boxes.
  - workflow.md: documented the new archive/validate behavior.

### Verification

- `task.py validate` across all 134 task dirs (active + archive): 0 failures.
- Archive-fallback path exercised: reverted one reference to the stale active path → validate passes with "resolved via archive".
- End-to-end regression: created a throwaway task with self-reference context, archived it → reference auto-rewritten, unchecked-box warning emitted, validate passed; probe removed afterwards.
- No product code, bench, or runtime behavior touched; metadata + tooling only.

### Notes

- `.trellis/` is gitignored; only a subset is force-tracked. Commit stages the affected tracked files plus force-adds the scripts and repaired task metadata (same practice as prior archive commits). workflow.md remains untracked (Trellis-managed).
- Legacy 2026-06/07-era tasks keep unchecked boxes + note; reconstructing evidence for them is a separate decision.

## 2026-08-08 — Archive acceptance evidence reconstruction (08-08-legacy-archive-evidence-reconstruction)

**问题**：上一轮给 19 个 2026-06/07 归档任务写入模板式"归档一致性注记"，未判定验收点。
**处理**：S1（任务内记录）→ S2（git 提交）→ S3（现行代码/测试/产物）三级证据重建。
实测基准：typecheck、npm test 520+6+8+5、cargo test --lib 401、clippy（66 既有无新增）、npm build PASS、src-tauri cargo check。

**结果（119 条未勾选 → 102 达成 / 11 部分 / 6 未达成）**：
- 达成 102：逐条附【证据：S1/S2 hash/S3 复核】；未勾选 17 条附【判定：理由】。
- 关键 S1：07-05-pass2 (result.md + 31 张截图)、seek-race bench 后测；S2：0f55d47/f51e9c5/e03103b/adfbb29/628dfabe/8003f62/43d143a/22d48de/9ba3dcf/9b242c8/b962568/eda3c20/2bd2de8/283807e/b8e60db/4f3147e/f8c3b91/05d589c 等。
- 不可重建/未达成 6：madge 脚本缺失、SSRF resolved-IP（移交 07-02-server-fetch-hardening）、detail-routes 截图、color 截图、07-13 TBD 占位、07-18 前端空状态。
- 部分 11：运行时验证缺失类（返回路径 6 条、overlay 运行时 2 条、no_alloc 断言、peer color 静态复核、06-03 单测）。

**预防复发**：今后归档任务必须逐条记录验证证据（测试输出/commit/截图）后再 archive；`task.py archive` 的未勾选框警告即为此服务。

**附带**：git 跟踪面回滚（aca5240，26 个旧归档文件移出 git，磁盘元数据保留）。

## 2026-08-08 — Memory footprint & leak audit (08-08-memory-footprint-audit)

**实测**：release 重建后启动真实应用，31 分钟进程树采样（WMI + 内建 /diagnostics/runtime）。
- 整树空闲 ≈ 495–505 MB WS / ~298 MB private（WebView 树 ~420 MB 占 85%，壳 36 MB，sidecar 40 MB）。
- 31 min 无泄漏：WS 斜率 −0.29 MB/min、PB −2.04 MB/min，净变化 −16.3/−24.8 MB；WebView 进程数恒定 6。
- 播放场景（独立实例）：10×切歌循环账本 22–29 MB 交替、峰值 51 MB、释放路径完善；240s 曲目整曲缓冲 176 MB PCM → sidecar 单进程 221 MB WS。
- 关键上限：DECODE_MAX_MEMORY_MB 默认 2048 MiB（仅兜底），PCM 窗口 streaming_pcm_window_limit_mib 默认 256 MiB（84% 大头）。
- 优化空间合计 ~300–400 MB（最坏场景），全部为上限/策略裁剪（前工程项 library_track_view SQL 下推已在 backlog），无泄漏。
**产物**：research/report.md + data/（tree-residence.csv、playback-cycle.json、tone-long-diagnostics.json）+ scripts/sample-memory.ps1。

## 2026-08-09 — Browse-scenario memory audit (08-09-memory-browse-scenarios)

**自动化**：WebView2 CDP（--remote-debugging-port=9222）+ 零依赖 Node CDP 客户端（cdp-drive.mjs，全局 WebSocket/fetch），
WMI 5s 进程树采样并行。真实 UI 驱动：本地库滚动 4 轮、在线搜索往返 8 轮、混合播放。
- 纯浏览：sidecar 恒定 31-35 MB（浏览零影响）；DOM 恒 1149 nodes、JS heap 无累积（虚拟列表合格）。
- 搜索结果误触播放（长歌）：sidecar 31→222 MB（整曲缓冲）、整树 520→868 MB 峰值；20 分钟静置后 TOT WS −0.48 MB/min
  回落，DOM 20059→19462、JS heap 41.6→31.0 MB；sidecar 保持 222 MB（设计保留）。
- **判定：浏览路径无泄漏**；大头仍是播放整曲缓冲（256 MiB 窗口默认）与 WebView 基线（~545-605 MB）。
- 产物：report-browse.md + browse-mem.csv/settle-mem.csv/scene-log + 可复跑脚本组；归档 08-08 报告 §5/§6 增补。

## 2026-08-09 — Memory trim delivery (08-09-memory-trim-delivery)

**落地**：DEFAULT_STREAMING_PCM_WINDOW_LIMIT_MIB 256→128（config.rs），401 测试全绿；默认路径零行为影响。
**解码路径实测**（240s 曲目，sidecar）：legacy 全曲缓冲 208.8 WS/175.8 账本 → v2@128MiB 161.1/128.1 → v2@64MiB 96.9/64.1（省 48–112 MB）。v2 需 AUDIO_STREAMING_FIRST_BUFFER=true（env_flag 只认 "true" 字符串！"1" 无效——调试耗时点）。v2 默认化属行为变更，建议独立任务做全量播放回归。
**WebView2 参数**：baseline 463.4 WS/307.4 PB @6 procs；--renderer-process-limit=1 负收益（492.6）弃用；--disable-gpu 446.1 WS/199.7 PB（PB 省 ~108 MB），像素差 0.7/255 不可感知，但合成走软件路径有性能风险 → 记录不默认。
**结论**：当前默认路径下内存已无可无损裁剪项；真实大头（190 MB）为 legacy 全曲缓冲设计，切换 v2 窗口化才有质变。

## 2026-08-09 — UI 架构决策报告 (08-09-ui-framework-migration-report)

产出 architecture-comparison.md：4 方案矩阵 + 迁移成本估算（Avalonia 50–80 人日、egui/iced 65–120 人日，基于 106.4K 行/196 组件实测数），
结论**保持 Tauri 为主**（WebView 基线为 Chromium 固有、播放缓冲与架构无关、前端为 Solid 全量重写成本高、CDP 自动化资产专属），
混合方案为渐进路径；触发器：<300 MB 硬指标 / 完全原生视觉转向 / 技术栈偏好变化。已并入父任务结论。
（journal 已含上一轮 entry：架构决策——本次为报告产出记录）

## 2026-08-09 — WebView2 进程级优化：反证结论 (08-09-webview2-process-memory)

- 验证 --disable-gpu / --disable-breakpad / --disable-crash-reporter：参数注入成功（命令行动员），但 gpu-process 与 crashpad-handler 均**未消失** → WebView2 忽略这些开关，6 进程树（browser+gpu+crashpad+2×utility+renderer）为不可削减基线。
- 修正 trim 报告错误归因：−108 MB PB 乃采样时机/页面状态差异，非 disable-gpu 效果（勘误写入 trim 报告 §6）。
- rAF 帧间隔三组 6.05→6.06ms 无差异；procs 恒定 6。
- 结论：无可落地启动参数；剩余可变项仅歌词窗 renderer（已归 SMTC 路线）。无产品代码变更（不引入误导配置）。

## 2026-08-09 — 图片位图内存审计 (08-09-frontend-image-bitmap-audit)

- 方法：真实鼠标事件（Input.dispatchMouseEvent，.click() 不触发 Solid 事件委托 → 反直觉调试点）驱动导航 + WMI renderer 采样 + 图元统计。
- 关键发现：本地库歌曲列表为**全量渲染**（19,353 nodes / 598 imgs 全解码）而发现页虚拟化（1,155/63）；但 renderer PB 仅差 22–43 MB → renderer ~150 MB 为平台成本（V8/Blink/合成器），内容增量 ~25%。
- 结论：优化上限 30–45 MB（切片列表虚拟化，已列入 07-16 任务）；图片专用优化 ≤20 MB 不单独立项。更新架构报告口径（renderer 产品本）。

## 2026-08-09 — streaming-v2 窗口化默认化落地（含 gapless v2 换轨）

**背景**：用户指出"可能没用最新构建" → 时间戳验证确认二进制确实最新，真正根因是 **serde `#[serde(default)]` 对 bool 得 false**：audio_settings.json 无 `streaming_first_buffer` 字段 → 反序列化静默回 legacy 全曲缓冲。

**修复**：
1. config.rs：`default_streaming_first_buffer()` + `load_from_file` env 显式覆盖（env=false 对已有配置文件也成立——此前 env 只影响文件缺失路径，回滚失效）。
2. gapless v2：pending 会话槽（InstallPending/Cancel/abandon）+ callback EOF 换轨（Ready|EndOfStream 均可）+ supervisor `streaming_pending_ready` 节流 + pending metadata 交接。
3. 记账：`PcmWindow::create(owner)` + `reown()` —— preload 窗口挂 pending playback，换轨时转 active window；EOF 队列尾 abandon 回收死窗口。

**踩坑**：EOF 时 pending rt 状态是 EndOfStream(3) 而非 Ready(2)（短曲全量 < 窗口）→ 首批 swap 失败；debug 日志定位。

**实测**：gapless PASS（30s→10s 无缝，无重 load）；480s tone legacy 399MB vs v2 175MB WS（ledger 351.6 vs 128.1 MiB）；seek 120s/5s ±0.2s；403 tests；clippy 无新增；npm build PASS。
**决策**：窗口保 128 MiB（64 MiB 对超长曲有重复解码风险）。

commit 106e417 · 任务 08-09-streaming-v2-window-default 待归档。
## 2026-08-09 — 64 MiB 窗口对照实测 + v2 seek 排障

- A/B：128 vs 64 MiB（env AUDIO_STREAMING_PCM_WINDOW_LIMIT_MIB），480s 曲 20 次跨窗 seek + gapless。
  64 MiB 零 rejection/零欠载，seek 误差与 128 完全一致（settle 1.6s 后 ~1.62s，实际位置偏差 ~0.02s），
  WorkingSet 174.4→110.3 MB（−64 MB，−37%）。结论入 verification-report.md §3.1；§4 补 swap 后
  ledger 记账滞留实测（64 轮 active=128.1 = 旧 64.1+新 64.1）。
- 排障插曲：20 次 seek 全失效 -> 加 6 处埋点 -> 发现端点错误：`/domain/queue/seek` 未注册路由，
  命中 cors_preflight（default_service）返回空体 200；真实端点是 legacy `/seek`。v2 跨窗 seek 本身
  一直正常（apply_source_seek 链路完整）。保留 info 级 seek telemetry（entry/command/publish/apply/warn）。
- 顺带修复：load_from_file 缺 AUDIO_STREAMING_PCM_WINDOW_LIMIT_MIB env 显式覆盖（与 first_buffer 对齐），
  低内存档位切换对已存在配置文件生效。
## 2026-08-10 — swap 旧窗口释放修复（gapless 假象揭穿）

- 目标：换轨时释放旧窗口。排查发现更深缺陷：preload 与 active 共用 load_generation，
  CallbackWindowCache 只按 generation 换 reader → 换轨后 callback 仍读旧曲目窗口
  （tone 素材掩盖，之前"无缝"验证全部无效）；旧窗口被 cache reader 钉死，
  PcmWindow 永不 drop → ledger 128.1 与物理页永久滞留（此前误判为 owner-transfer API 缺失）。
- 修复：refresh 支持 reader 缺失重绑 + retire_reader()；try_activate_pending_v2 swap 时
  显式 retire 旧 reader（Arc 进 retire 队列，audio 线程 drop）。
- 实测（64MiB）：PcmWindow drop 首次出现（origin=440s 帧）；swap 后 ledger active=64.1
  （原 128.1）；WS 118.7→54.9 MB（=基线 47.4+10s 实际页）；三曲连放两次 swap 全绿；
  20× 跨窗 seek 无回归。跨窗 seek 不受影响（重置同一窗口）。
- 注意：gapless 声音真实性首次被验证（rebind 到新窗口）；880Hz/440Hz tone 对照是
  这次发现假象的关键手段。

## 2026-08-10 WebView2 托盘隐藏销毁主窗口（destroy-on-hide）

- 背景：实测确认 Lyne 自身 WebView2 单环境单树（browser+renderer+gpu+utils ≈ 202-444 MB）；歌词窗口已按 label 分流轻量化（main.tsx）；最小化对 WebView2 内存无影响（804→818 MB）；微软三项中"环境共享"已满足。
- 决策（用户拍板）：点 X 进托盘时销毁主窗口 webview，托盘点击重建。
- 实现（apps/desktop/src-tauri/src/main.rs，commit 2f2f3261）：
  - CloseRequested(main) → prevent_close + 存 outer_position/inner_size（MainWindowGeometry state）→ destroy；
  - ExitRequested 在 MAIN_HIDDEN_IN_TRAY 时 prevent_exit（sidecar 继续播放）；
  - 托盘新增"退出 Lyne"菜单（清除标志后 app.exit 走 RunEvent::Exit → shutdown_backends）；
  - restore_main_window：窗口不存在时 WebviewWindowBuilder 重建（1220x780/min 980x640/无装饰）+ 几何恢复 + debug 下 open_devtools；
  - main Destroyed 仍连带关闭 desktop-lyric。
- 实测：WM_CLOSE 后 Lyne WebView2 树 360 MB → 0 MB，app 与 audio_server 存活（端口 5582 持续监听），日志无 panic。
- 遗留：托盘点击恢复路径自动化受 Win11 托盘结构限制（UIA 不可见/ToolbarWindow32 缺失/Win+B 遍历未命中），待用户手动验证。
- 任务：08-10-desktop-tray-destroy-webview（子任务，挂 memory-optimize-execution 父任务）；验收 5/6，恢复项待手动验证。


## Session 16: Songs list virtualization closeout

**Date**: 2026-08-10
**Task**: Songs list virtualization closeout
**Branch**: `feat/desktop-lyric`

### Summary

Bounded the library viewport, verified 592-to-16-row virtualization and about 30 MiB renderer savings, and recorded runtime evidence.

### Main Changes

- Detailed change bullets were not supplied; see the summary above.

### Git Commits

| Hash | Message |
|------|---------|
| `59e13d0b` | (see git log) |
| `68de3d1a` | (see git log) |

### Testing

- Validation was not recorded for this session.

### Status

[OK] **Completed**

### Next Steps

- None - task complete


## Session 17: Streaming v2 window default closeout

**Date**: 2026-08-10
**Task**: Streaming v2 window default closeout
**Branch**: `feat/desktop-lyric`

### Summary

Aligned the frontend streaming PCM window fallback to 128 MiB, synchronized model coverage and verification evidence, formatted the task-scoped Rust paths, and passed the full frontend and Rust validation gates.

### Main Changes

- Detailed change bullets were not supplied; see the summary above.

### Git Commits

| Hash | Message |
|------|---------|
| `d6752ce5` | (see git log) |
| `f898ac8f` | (see git log) |

### Testing

- Validation was not recorded for this session.

### Status

[OK] **Completed**

### Next Steps

- None - task complete


## Session 18: WebDAV credential-origin binding closeout

**Date**: 2026-08-11
**Task**: WebDAV credential-origin binding closeout
**Branch**: `feat/desktop-lyric`

### Summary

Bound WebDAV Basic Auth to persisted source identity, enforced same-origin href/redirect policy, persisted queue source ownership, and validated 428 tests.

### Main Changes

- Added typed `MediaSourceAccess` and persisted queue source identity so
  credentials and destination policy cannot be separated.
- Enforced configured WebDAV origin/collection boundaries for hrefs and
  redirects, including multi-source and public playlist handling.
- Pinned `audio-engine-core` revision
  `5389c32f66c52c2d0b870acdeae4b20cf9c9de47`.

### Git Commits

| Hash | Message |
|------|---------|
| `a275babb` | (see git log) |

### Testing

- `cargo check --locked --tests` passed.
- `cargo test --locked`: 428/428 passed.
- `cargo clippy --locked --lib --tests --message-format=short` exited 0.

### Status

[OK] **Completed**

### Next Steps

- Resume `07-02-server-fetch-hardening` after removing WebDAV boundaries
  already closed by this task from its residual scope.

## Session 19: audio-engine-core 1.0.1 integration closeout

### Scope

Task `08-12-audio-engine-core-1-0-integration`. Migrate AudioPlayer from
`5389c32f` to `af589988` (`1.0.1`) and move every call site to the stable 1.0
API. This was a source migration, not a version bump: the target exposed ~93
library and ~121 test/bench errors.

### What Changed

- Typed `MediaLocation` decoder/loudness inputs through `MediaSourceAccess`;
  `LoudnessSourceIdentity` for cache and persistence keys.
- New `src/player/resample_stream.rs` as the single driver over the core's
  caller-owned `StreamingProcessor` resampler contract. The realtime callback
  reuses its preallocated reserve and stays allocation-free.
- Fallible `DspChain` / limiter / dynamic loudness / noise shaper construction,
  propagated at all five build sites.
- `ConvolverControl` replaces the `ArcSwapOption` kernel slot, with disposal
  kept on the control thread.
- Removed HTTP-policy APIs replaced by the app-owned remote-fetch boundary.

### Two Real Bugs Found During Verification

The migration compiled, passed 442 tests, and passed every bench gate while
still containing an inaudible-convolution bug. Both were found by review, not
by the suite.

1. `build_dsp_chain` never published the chain rate to its stages.
   `DspChain::add` validates the rate but does not propagate it, and
   `ConvolverProcessor` defaults to 44_100 Hz and silently passes audio through
   on a kernel-rate mismatch. IR/FIR convolution was inaudible at 48/96 kHz —
   the common Windows shared-mode default — on every chain, including the
   rebuild that fires on each track load. Core's own
   `OutputChainBuilder::build_callback_chain` closes this with
   `chain.set_sample_rate(...)`; the app's builder omitted it.
2. The convolver registry pruned by `ConvolverControl::is_quiescent()`. That is
   core's teardown check for a *stopped* publisher set and is also true for a
   live-but-idle chain with no kernel yet. Registering a second chain evicted
   the playing one, so a later IR load published into nothing. Registration
   lifetime now follows the owning chain through an app-owned liveness flag on
   a `TrackedConvolverProcessor` wrapper.

Also fixed: `dsp_stage_error_count` was write-only while its doc comments
claimed it was surfaced; it is now a `PlaybackDiagnostics` field.

### Lesson: a passing realtime test can be tautological

My first regression test for bug 2 asserted only non-silence after publishing a
**unit** impulse. Two independent reasons it could never fail:

- a convolver with no kernel is a **passthrough**, not silence;
- a single-frame unit impulse is the identity filter.

`no_kernel`, `unit_ir`, and `quarter_ir` all produced byte-identical output. The
test passed while the convolver did nothing, which is exactly how bug 1 survived
the whole migration. Realtime DSP tests must baseline against the no-kernel
passthrough output and use a non-identity kernel. I now verify a new regression
test by removing the fix and watching it fail before trusting it.

### Git Commits

| Hash | Message |
|------|---------|
| `16221794` | feat(deps): integrate audio-engine-core 1.0.1 |

### Testing

- `cargo check --lib` and `--all-targets`: 0 errors.
- `cargo fmt --all -- --check` pass; `cargo clippy --workspace --all-targets
  --locked` 0 errors.
- `cargo test --workspace --locked`: 445 passed, 0 failed, 1 ignored.
- `audio_callback_chain_perf`, `audio_callback_output_path_perf`,
  `audio_resampler_streaming_perf`: all `verdict=passed mode=check`;
  output-path reports zero deadline misses. Check-mode proves measurement
  integrity, not device or end-to-end latency.
- Tauri crate: `cargo check --all-targets` 0 errors, `cargo test` 19 passed.

### Spec Updates

- New DSP chain construction contract and shared resample driver contract in
  `backend/quality-guidelines.md`.
- `backend/remote-fetch-boundaries.md`: removed `HttpAddressPolicy`, corrected
  the owning revision, and recorded that core 1.0.1 policy is unconditional, so
  a LAN/private WebDAV source can no longer be opened.
- `backend/directory-structure.md`: `audio-engine-core` is an external pinned
  git dependency, not a workspace member; `AudioProcessor` is now
  `StreamingProcessor` + `FixedInPlaceProcessor`.

### Status

[OK] **Completed**

### Next Steps

- `07-02-build-ci-hygiene` still owns removing the dead `pyo3`/`numpy`
  dependencies and the `python` feature. A sub-agent deleted them here; I
  restored them to keep this diff to the one revision line.
- Accepted residual: convolver drop ordering is safe by current call sites, not
  by construction. The liveness flag clears before the inner processor's drop
  completes, so a future chain drop from the audio thread or a worker needs a
  re-check.


## Session 20: Cross-layer HTTP, WS, and settings contract fixes

**Date**: 2026-09-06
**Task**: Cross-layer HTTP, WS, and settings contract fixes
**Branch**: `master`

### Summary

Completed authenticated readiness, generated route inventory, atomic online settings, versioned runtime receipts, ordered WS snapshots, and isolated smoke coverage. Rust: 467 passed and 1 ignored; desktop: 527 focused tests plus 19 script tests, typecheck, and build passed. Final compile has no warnings. Current task archived locally; ignored backend specs and task records remain local. No push.

### Main Changes

- HTTP registration and inventory share 137 route declarations; settings persist before publication; revision receipts and WS snapshots keep desired/effective state ordered. The first two commits were compiled in an isolated worktree to verify their dependencies.

### Git Commits

| Hash | Message |
|------|---------|
| `b9801d8` | fix(server): centralize HTTP route and runtime contracts |
| `4897a79` | fix(player): version audio settings lifecycle acknowledgements |
| `9f7b37f` | fix(ws): publish ordered audio settings snapshots |
| `b0ab1d8` | test(contract): add cross-layer smoke coverage |
| `5989ee8` | chore(frontend): align NCM bundle budget naming |

### Testing

- Passed formatting, Rust library tests/build/check, desktop tests/typecheck/build, inventory export, and smoke coverage. Evidence: `.tmp/contract-smoke-cL0xyF/report.json`; full record: `.trellis/research/archive/2026-09/09-06-cross-layer-contract-fixes/legacy/validation.md`. Real output smoke covered shared mode, without NCM upstream traffic.

### Status

[OK] **Completed**

### Next Steps

- Broader naming, large-file, and plugin-broker concerns remain outside this completed task.

## Session 21: Four-way comparison learning (Lyne / SPlayer / SPlayer-Next / Folia)

**Date**: 2026-09-10
**Task**: `.trellis/research/archive/2026-09/09-10-four-way-comparison-learning`(created this session, in_progress)
**Branch**: `master`

### Summary

Per user request, added Folia as a learning target alongside SPlayer, then produced an independent four-way architecture/engineering comparison document. Created task 09-10 (prd/design/implement reviewed by user via questionnaire: four-way scope, standalone document form). Sub-agents were blocked by pi external-directory permission + relay rate limits, so evidence collection was done in-session: 4 architecture fact cards + comparison.md under `research/`.

### Artifacts (task-local, .trellis ignored by git)

- `09-10-four-way-comparison-learning/prd.md` — scope: 7-chapter standalone comparison doc (R1), learning-goal checkables (R2)
- `.../design.md` — doc information architecture, 事实/推断 separation, snapshot semantics
- `.../implement.md` — evidence-card → comparison.md → review gates G0–G2
- `.../research/cards/{lyne,splayer,splayer-next,folia}.md` — architecture fact cards
- `.../research/comparison.md` — 7 chapters, evidence-anchored

### Key Findings (extracted for journal)

- **Scale snapshot (2026-09-10)**: Lyne src ≈31K TS + ≈58K Rust; SPlayer src ≈67K + electron 11K + native 6.6K; SPlayer-Next src ≈47K + electron 23K + native 9.8K; Folia src ≈115K + main.cjs 6.7K single file.
- **Memory (from 09-07 baseline)**: Lyne idle 522MB WS (WebView2 442MB = 85%); playing 701MB; tray 722MB. WebView2 constant cost is the Qt PoC driver.
- **Folia**: strongest lyrics pipeline (50+ files: cjkSemanticLayout/graphemeTiming/chorusResolver/awlrcContainer) + strongest runtime memory engineering (pixiTextureBudget PoT bucket analysis: 640→700px window = GEM 628→822MiB +31%; visualizer-memory-probe by Chromium --type=). Proves GPU render memory is platform-independent — supports qt-poc gate argument.
- **SPlayer**: mpv subprocess + TCP IPC; AMLL integration via @applemusic-like-lyrics; taskbar lyric dual-window (Rust napi); Automix complete (reference for 07-31-automix).
- **SPlayer-Next**: main/services split (20+ files) best-in-class; hono+WS local server closest to Lyne's audio_server shape; MCP bounded sessions (reference for 07-31 plugin-ecosystem-mcp); lyricTtmlCache DB layer; three external lyric surfaces + dynamic island.
- **Learning routes**: F1–F5 (Folia) → amll-lyrics-render / qt-poc / dynamic-cover-theme / external-media-surfaces; S1–S5 → amll-lyrics-render, external-media-surfaces, automix; N1–N5 → online-download, plugin-ecosystem-mcp, external-media-surfaces, amll cache design.
- **Conclusion**: Lyne + Folia share "loopback service + protocol client" shape (validates Qt PoC UI-replaceability premise); lyrics is the common gap battlefield (Folia self-built vs SPlayer AMLL-integrated vs SPlayer-Next cache-first).

### Testing

- No production code changes; nothing to test. Folia clone remains in /tmp only.

### Status

[WIP] Comparison doc complete (G0/G1 passed); awaiting user review of research/comparison.md + learning-goal list; then close task (G2) and archive routinely.


## Session 22: Four-way comparison closeout (G2 review + archive)

**Date**: 2026-09-12
**Task**: Four-way comparison closeout (G2 review + archive)
**Branch**: `master`

### Summary

G2 复核通过(修正 58K→59K 口径),学习目标清单登记,09-10 任务归档

### Main Changes

### Summary

Closed task 09-10 (four-way comparison learning) at gate G2. User approved proceeding ("继续"); performed the Phase 3 review pass, registered the learning-goal list, and archived to `.trellis/research/archive/2026-09/09-10-four-way-comparison-learning/`. No production code changes.

### Review pass (G2 复核)

- Evidence anchors spot-checked across all 4 fact cards vs comparison.md: scale numbers, commit snapshots, key file paths (main.cjs 6721 lines, Lyric API 32109, pixiTextureBudget PoT buckets 640→700px → GEM +31%) all consistent.
- fact/inference labeling consistent: 推断 markers present on every non-verifiable claim (Folia routing, SPlayer-Next WebGL absence, SPlayer memory engineering, native engine precision).
- 口径 consistent with gap-matrix (完成/部分/WIP/缺失/独有 reused, no duplicate tables).
- Fixed one drift: comparison.md §4 Rust/native row said ~58K; measured `src/ + crates/` = 59,045 lines → corrected to ~59K(src+crates), matching card lyne.md.
- Referenced assets verified on disk: `06-30-content-experience-parity/research/gap-matrix.md`, `tmp/qt-poc/memory-baseline.md`.
- Folia /tmp clone already cleaned; card snapshots (commit e51454c, 2026-09-10) are the durable record, as designed.

### Learning-goal list (registered; routes bound to Trellis tasks)

- **Folia**: F1 lyrics pipeline → 06-30-amll-lyrics-render; F2 runtime memory probe method (--type= sampling) → 09-07 qt-quick-poc R2/R4 + 08-09; F3 texture budget/render downscale → 06-30-dynamic-cover-theme, 07-14; F4 external control surface (Stage API with quota) → 07-31-external-media-surfaces, MCP; F5 AI theme pipeline → observation only.
- **SPlayer**: S1 AMLL integration vs self-build cost → 06-30-amll-lyrics-render; S2 taskbar lyric dual-window (Rust napi) → 07-31-external-media-surfaces; S3 IPlaybackEngine multi-backend → candidate (low); S4 Automix → 07-31-automix-product-loop; S5 visual parity baseline → 07-04-splayer-ui-parity.
- **SPlayer-Next**: N1 main-process service split → candidate (architecture hygiene); N2 download loop + DB layering → 06-30-online-download; N3 MCP bounded sessions → 07-31-plugin-ecosystem-mcp; N4 native media control matrix + dynamic island → 07-31-external-media-surfaces; N5 TTML lyric DB cache → 06-30-amll-lyrics-render (cache-first design).
- **Lyne keep-items** (no chasing): 64-bit/SoX VHQ/WASAPI chain with bench_gate; WS bearer + dynamic-port service model; no-URL-router SolidJS architecture.

### Key conclusions (for future sessions)

1. Lyne's "Rust in-process engine + protocol-client UI" is the lowest-coupling shape of the four; closest to Folia's loopback-service form → validates Qt PoC UI-replaceability premise.
2. Lyrics is the biggest shared gap; 06-30-amll-lyrics-render should decide with F1 (self-build reference) + S1 (integration cost) + N5 (cache-first) on the table.
3. Memory accounting has three layers: WebView2 resident (440MB idle WS, Lyne-only), GPU render memory (stack-independent, Folia-proven), playback memory in separate process (mpv/native).
4. Next actions: cite F2/F3 evidence in 09-07 R4; reference S2+N4 when planning 07-31-external-media-surfaces.

### Testing

- No production code changes; review-only. Line-count claim re-measured and corrected (59,045).

### Status

[OK] **Completed** — task archived to `.trellis/research/archive/2026-09/09-10-four-way-comparison-learning/`


### Git Commits

(No commits - planning session)

### Testing

- Validation was not recorded for this session.

### Status

[OK] **Completed**

### Next Steps

- None - task complete


## Session 23: P2托盘生命周期与原生输入验收交付

**Date**: 2026-11-15
**Task**: 11-12-desktop-system-integration（P2阶段）
**Branch**: `master`

### Summary

P1动作分发与P2托盘/关闭策略/单实例/可见性分别独立提交。Cookie实测暴露同层Dialog的确定性无障碍ID冲突，最小两行layer修复后主动激活native a11y，完整真实输入复验通过。

### Main Changes

- 托盘popup、关闭偏好、单实例唤醒、有界退出，以及隐藏时UI时钟/输入拖动取消；完整发布来源228文件，仅四份vendor源码差分。

### Git Commits

| Hash | Message |
|------|---------|
| `31637bb` | refactor(desktop): unify native action dispatch and relative controls |
| `d43fcab` | feat(desktop): add tray lifecycle and single-instance integration |

### Testing

- 输入249项、滑块21项、滑块集成后串行应用686项通过；最终两行Dialog修复fmt/严格Clippy/build通过，原生a11y主动激活的Cookie实测5/5、12帧SHA绑定复核、主/辅助/second均exit0。
- 首轮产品abort、第二轮fixture前台失败、满盘链接失败及并行压力49/50失败均保留；不伪装为无失败。

### Status

P1/P2有界阶段已独立交付。系统集成及引擎整任务保持open；物理输入、Explorer重启、DPI深色、release性能、真实设备听感不归档。

### Next Steps

- 按既定路线评审并激活播放工具箱：菜单、输出信息、EQ，然后AB/定时停播。


## Session 24: 播放工具箱菜单输出信息与EQ阶段提交

**Date**: 2026-11-16
**Task**: 播放工具箱菜单输出信息与EQ阶段提交
**Branch**: `master`

### Summary

P1/P2代码已独立提交并通过自动化门禁；性能采集因内存门限在测量前拒绝，物理交互/成对视觉/听感及P3/P4仍待完成，任务保持进行中。

### Main Changes

- Playback-toolbox P1/P2 work is committed separately: backend `cdf2aa0`, desktop `5b9d2ce`; no push.
- Live output diagnostics track confirmed stream instances and clear terminal failures; EQ enabled/preamp state has one persistent owner.
- Per-chain EQ handoff and 1024-source-frame preamp avoid callback allocation and preserve external room IR. Preview updates coalesce and final commit/cancel remain explicit.
- The toolbox has output information and EQ with 11 shared sliders, presets and reset; subscriptions stop when closed/hidden.
- Final IIR seed fix: 27 debug EQ/allocation-guard tests; desktop 127 tests; strict Clippy, release build and silent real-output integration all pass. Earlier full backend run: 601 passed, 1 ignored, before the final seed patch.
- Directed-message normal/compact/full UI evidence and settings readbacks are in `.trellis/research/11-12-playback-toolbox/research/p2-validation.md`. These are not physical-input or paired-reference acceptance.
- Baseline `ebc1adf` and candidate headless DSP-chain benches both build and pass runtime closure checks. `p2-perf-01` stops before measurement because 1,695,277,056 bytes available memory is below 2 GiB; zero timing samples and no accepted performance claim.
- Baseline checkout and frozen executable/source manifests remain in task research. Rustc 1.99.1, Cargo 1.99.1, x86_64-pc-windows-msvc, optimized bench profile.
- Toolbox remains `in_progress`: physical drag/focus, paired reference visuals, performance and audible/shared-exclusive-fallback acceptance remain open; AB loop and timer are not implemented. Independent engine device/listening acceptance is not closed by these tests.
- Task research and the backend control-plane spec are locally retained under existing `.trellis` ignore rules; the tracked frontend spec and this journal ship with the commits.


### Git Commits

| Hash | Message |
|------|---------|
| `cdf2aa0` | feat(audio): expose confirmed output and equalizer state |
| `5b9d2ce` | feat(desktop): add playback toolbox and equalizer controls |

### Testing

- Final seed patch: 27 debug EQ tests with allocation guard; desktop 127 tests; strict Clippy, release build and runtime closure pass.
- Explicit silent default-output integration passes; SettingsService watch confirms receipts without snapshot-poll reconciliation.
- Earlier full backend suite: 601 passed / 1 ignored before the final seed patch; no claim that it was rerun afterward.
- Paired DSP bench compilation passes; performance collection rejected before measurement because available memory is below 2 GiB. Zero timing samples.
- `git diff --check` passes. No Rust source changed after the recorded final checks.

### Status

**Stage committed; playback-toolbox task remains in progress and is not archived.**

### Next Steps

- Retry paired headless performance into a fresh directory when at least 2 GiB is available; retain exact source/binary identities.
- Finish physical gestures/focus, matching reference visuals and hardware/listening acceptance; keep independent engine device tests open.
- Proceed to AB loop and sleep timer in the approved order after the P2 gates.


## Session 25: Bounded shared resume probe and 800 real-output cycles

**Date**: 2026-11-16
**Task**: Bounded shared resume probe and 800 real-output cycles
**Branch**: `master`

### Summary

Added an isolated headless shared-output probe and process-owning collector. Four real-child lifecycle tests, strict example Clippy, release runtime closure, full cargo fmt and diff checks pass. At 64/128 MiB, 200 short-pause resumes and 200 paused out-of-window source-seek resumes each passed (800 total); zero new underrun/DSP/shortfall, normal joined shutdown, maximum observation 84.9507ms. Source seek adoption verified independently; private source serials differ from window seek receipts. Engine task remains open for FLAC/HTTP, long holds, rapid paired seeks, device switching, forced callback death, continuous handoff and listening. Toolbox paired performance remains pending: latest available memory 1957941248 bytes, below unchanged 2GiB gate. Standalone evidence is research/shared-resume-20261116.md. No production audio behavior changed; separate formatting-only EQ match-arm fix.

### Main Changes

- Added the isolated Rust device probe, bounded Python collector and lifecycle tests.
- Recorded the PCM subset and preserved the independent engine acceptance gates.

### Git Commits

| Hash | Message |
|------|---------|
| `2ed229e` | style(audio): normalize EQ seed error arm formatting |
| `b875ec9` | test(audio): add bounded shared resume device probe |

### Testing

- Strict example Clippy, release/runtime closure and 4 real-child lifecycle tests pass.
- 800 actual shared-output cycles pass with independently checked raw evidence.
- Full workspace fmt and diff checks pass; the existing format-only arm was corrected separately.

### Status

Scoped probe implementation complete. Engine, system/toolbox acceptance and the overall roadmap remain in progress; no task archived.

### Next Steps

- Continue the untested device/source/duration/listening matrix without conflating it with unit tests.
- Retry paired toolbox performance only when the unchanged 2 GiB free-memory gate is met; latest check was 1,957,941,248 bytes.
- Keep UI/physical-input acceptance open and continue AB/timer only after the existing P2 gates.


## Session 26: Commit slider cancellation fix and accept scoped installed EQ visuals

**Date**: 2026-11-16
**Task**: Commit slider cancellation fix and accept scoped installed EQ visuals
**Branch**: `master`

### Summary

User approved the nine-file fix; e7676fd preserves the pre-existing staged performance report. User-assisted installed reference yielded 11 verified raw captures. Accepted only 1280x800/96DPI/light implemented menu rows and enabled-flat EQ. Reference quit normally; native collector stopped after valid captures on external geometry change and cleaned its owned process. Full P2 remains open. User chose to leave coverage.json metadata uncommitted; no archive, push, or additional commit.

### Main Changes

# 安装版与原生工具箱 / EQ 有界视觉对照

日期：2026-11-16。用户亲自完成安装版欢迎页后，同一实例继续采集。结论：**关闭 1280×800、96 DPI、浅色、普通播放器下，已实现的两项菜单与启用 Flat EQ 的静态视觉子集**；整个 P2 仍为 in_progress。本轮没有发现需要修改生产界面的新问题。

## 身份与环境

- 安装版 SPlayer-Next 1.2.0：`F:/Splayer-Next/SPlayer-Next.exe`；EXE 与 app.asar 哈希见 `manifest.json`。实际 renderer 为 `file:///F:/Splayer-Next/resources/app.asar/out/renderer/index.html`。
- 新建 fixture 路径隔离，Chromium 代理和代理环境限制；不宣称 OS 级网络隔离。用户完成欢迎流程，没有复用其现有 profile。
- 原生二进制：`target/release/lyne-desktop-gpui.exe`，SHA-256 `5b73f4ea0c45a38fa695d3bd07418039ea0eb8f2980977e224f408f77bacccc1`；源码修复已提交 `e7676fd`。二进制在该提交前完成构建，提交只收录相同已验证源码。
- 两边加载同一份生成的 `silence.wav`：48 kHz、单声道、16 bit、30 分钟。安装版经 `config.set(library.scanDirs)`、真实 `library.scan(false)` 与“播放全部”按钮载入。
- 截图为 owned HWND 的 PrintWindow 原始 client 像素，均 1280×800 / 96 DPI。比较图只裁剪拼接，没有缩放或修改控件像素。播放时间、标题扩展名、歌词、品质标注和曲库工具栏不在本轮验收范围。

## 对照结果

| 对象 | 安装版 | 原生 | 结论 |
| --- | --- | --- | --- |
| 更多菜单 | 五项，右下锚定、宽 128、行高 32 | 已实现两项，保持相同锚点/宽度/行高 | 已实现项视觉子集通过；播放速度、AB、定时关闭仍按各阶段规划 |
| EQ 启用 Flat | 540×402，左上 (370,199) | 540×448，左上 (370,176) | 同中心、同宽度；原生增加已约定的 46 px IIR/FIR 模式行 |
| 前级与十段 | 前级单列分隔；31/62/125/250/500/1k/2k/4k/8k/16k；全 0 dB | 相同列数、顺序与中心位置关系 | 通过本轮静态对照 |
| 预设与底部按钮 | 默认选择框、启用开关、重置/关闭 | 布局及样式相符 | 通过启用 Flat 子集 |
| 初始启用状态 | fresh profile 为 false | 当前原生 fixture 默认 true | 配置差异，明确保留；不擅改旧配置缺字段兼容默认 |
| 关闭态 / 预设弹层 | 已采参考 05 和 08；完整文案见 029 回执 | 本轮未取得成对截图 | 保持未关闭，不从参考单边截图推断原生通过 |

安装版预设 DOM 文案：默认、流行、摇滚、古典、电子、重低音、人声、舞曲、轻音乐、自定义。弹层截图显示滚动区域上半段，不声称所有项目同时在视口内。

## 原始证据

- 菜单：`captures/03-menu.png` 对 `../p2-native-paired-20261116/captures/000001.png`。
- 启用 Flat：`captures/06-eq-enabled.png` 对 `../p2-native-paired-20261116/captures/000002.png`。
- 安装版默认关闭：`captures/05-eq-disabled.png`；实际展开预设：`captures/08-eq-presets-open.png`。
- `eq-paired-comparison.png` 是等比例裁剪后的展示图；验收依据仍为原始截图和 sidecar。
- `evidence-index.json` 列出全部 11 张原始截图哈希；`finalize.py` 独立校验 PNG 哈希、尺寸与清理结果。
- 023 启用的即时 DOM 回读早于框架更新，`aria-checked` 尚为 false；持久化为 true。025 回执再次确认 DOM 为 true、持久化为 true，且 06 图显示启用态。

## 失败与清理边界

- 原生采集器在 000002 截图之后检测到外部改变窗口几何，按既有保护停止；仅清理它自己启动的 PID 34784，退出码 1，`terminated_by_harness=true`。前三张截图在几何变化前生成且哈希有效，但**本轮原生采集不是完整正常退出流程**。此前手势回归的正常退出证据仍独立保留。
- 安装版菜单因外部操作关闭，016 请求匹配不到菜单项而失败；观察当前状态后 020 从实际界面重新打开 EQ。没有用失效坐标盲点。
- 025 的 synthetic click 未展开预设，07 图仅是关闭弹层的 EQ。随后使用 scoped CDP pointer press/release，029 文案和 08 图共同证明实际展开。两张图不混用。
- 安装版通过 `window.api.window.quit()` 正常退出，退出码 0，无剩余已知子进程。collector 的通用 `quit.method` 字段仍写着 `Browser.close`；真实请求以 `commands/031-quit.json` 的 expression 为准，索引明确注明该标签缺陷。
- 两个后台 job 已回收。本轮不声称物理鼠标、触摸、焦点捕获、UIA、可听性能或生命周期矩阵通过。

## 审查和剩余门

root 逐图核对，eq-review 只读复核同一组原图，最终结论同样限定为 96 DPI / 浅色 / 两项菜单 / 启用 Flat。无需生产界面修复。

剩余：成对禁用/预设/紧凑/全屏/深色/其他 DPI/动画、物理输入/焦点/UIA、完整性能与共享/独占/回退听感；release doctest 既有调试符号导入失败。AB 循环与定时关闭没有开始实现。

本目录和其他 `.trellis/tasks/` 证据按当前仓库规则被忽略，仅保留在工作区；不得声称原始图片已随 `e7676fd` 入 Git。跟踪状态更新位于 `apps/desktop-gpui/reference/coverage.json`。


### Git Commits

| Hash | Message |
|------|---------|
| `e7676fd` | (see git log) |

### Testing

- Validation was not recorded for this session.

### Status

[OK] **Completed**

### Next Steps

- None - task complete


## Session 27: Resume toolbox P3/P4 implementation and scoped native acceptance

**Date**: 2026-11-17
**Task**: Resume toolbox P3/P4 implementation and scoped native acceptance
**Branch**: `master`

### Summary

P3 slider cancellation and P4 sleep timer implemented uncommitted; 640 backend/135 desktop/23 vendor tests and strict checks pass; two native runs normal Quit with 76 responses and 97 PNG hashes. Manual Next pending-end, hidden expiry, update/cancel pass; final countdown typography awaits rebuild. Continue queue P0 and remove duplicate service reloads. No commit/push/archive.

### Main Changes

- Detailed change bullets were not supplied; see the summary above.

### Git Commits

(No commits - planning session)

### Testing

- Validation was not recorded for this session.

### Status

[OK] **Completed**

### Next Steps

- None - task complete


## Session 28: Native spectrum implementation and scoped lifecycle validation

**Date**: 2026-11-17
**Task**: 11-12-native-spectrum-visual
**Branch**: `master`

### Summary

Implemented opt-in GPUI spectrum using the existing FFT and weak monitor; fixed buffers and gated 60Hz sampling. Source-aligned reference geometry includes corrected oversampling neighbors. Task remains in_progress; no commit/push/archive.

### Main Changes

- Atomically pair 256 bins and actual output sample rate; preserve64-value WebSocket payload on a stack array.
- Native spectrum entity, existing preference/toggle/slider reuse, Beta settings and scoped invalidation.
- Probe-only production OpenPlayer/ClosePlayer/Hide/Quit action dispatch; no new application worker.
- Executable frontend/backend contracts and coverage updated; existing unrelated dirty code preserved.

### Git Commits

(No commits — working implementation, acceptance incomplete.)

### Testing

- Serial backend643/server54/desktop145 pass; final focused release5/5 and canonical release desktop146/2ignored; real-output integration1; strict ordinary/probe Clippy and fmt pass. Canonical build-desktop -Check exit0 includes ordinary release build and runtime staging;20 scoped source hashes show no drift.
- Frozen final candidate20101907f4c… on/off exit0; pause/off/full-exit/minimize/production tray Hide have zero read/paint increments.20PNG hashes and12-frame GIF/11 pixel-changing transitions audited.
- Follow-up: spectrum backup defaults/bounds/roundtrip release tests2/2 and strict release all-target Clippy pass. Reduced-motion real playback15.195→20.23s has zero read/paint over5s and normal Quit0; older failed/skipped attempts retained.
- CPU pair invalid below2GiB RAM; quiet retries restore memory but cursor rules still reject the pair. ETW denied, benchmark local unsupported, model image input unavailable across multiple continuation rounds. Reference worker launched no process/produced no evidence. Automatic goal blocked on acceptance; no accepted performance/paired visual claim.
- Evidence: `.trellis/research/11-12-native-spectrum-visual/research/implementation-validation-20261117.md` and `final-verification-20261117.json`.

### Status

**In progress — implementation and scoped lifecycle verified; acceptance open.**

### Next Steps

- Eligible visible CPU/RSS/frame workload pair on an approved machine; native settings interactions and image-capable installed-reference review. Reduced-motion functional and backup persistence gates are closed.
- Commit only this task's owned changes after reviewed scope, then archive once acceptance is complete.


## Session 29: Complete library scan roots and native acceptance

**Date**: 2026-11-19
**Task**: Complete library scan roots and native acceptance
**Branch**: `master`

### Summary

Completed R1-R6, scoped checks and real release acceptance; archived library-scan-roots-residue. Parallel work preserved.

### Main Changes

- Completed R1-R6 in existing library-scan-roots task: bounded coalesced queue, Full, multi-directory admission, persisted startup/watch settings, WebDAV folder admission and source identity migration, explicit removal cascades.
- Reused existing service/control/jobs/scan pipeline; one event-driven watcher, bounded per-root dirty state, 500-item remote batches and joined cancellation/shutdown.
- Aligned directory dialog with installed SPlayer-Next 1.2.0; verified real release queue/cancel, 4,800-track Full and empty local WebDAV admission.

### Testing

- Analysis 38/38, watcher 2/2, migration 2/2, native roots 6/6, desktop integration 2/2; strict app Clippy passes.
- Isolated HEAD plus only 35 task paths passes workspace all-target/all-feature cargo check; staged tree exactly matched the checked tree.
- Native-06 release acceptance exit 0, normal Quit, no foreground changes or surviving descendants. Add/modify/rename/delete 0.689-0.704s; 2,000 renames became one scan; removal preserved file SHA and rejected late recreation.
- Tray 21 samples per interval: watch off/on/post-burst one-core CPU 0.531/0.912/0.533 percent, maximum RSS 84.46/84.64/84.84 MiB. Low-RAM on/post-burst observations excluded from comparisons; no performance improvement claim.
- Historical whole-workspace queue/provider/Clippy failures and source drift from parallel work are retained in the report; no whole-workspace green claim.

### Status

Completed and archived: `.trellis/research/archive/2026-11/11-13-library-scan-roots-residue/`.
Report: `research/acceptance-20261119.md`. Unrelated dirty work remains intact.

### Next Steps

None for this task. Additional media-server playback, CUE parsing and full parity matrices retain their own task scopes.


### Git Commits

- `109ab42` — feat(library): complete queued scans and automatic root maintenance


## Session 30: Complete bounded MCP control and scoped acceptance

**Date**: 2026-11-20
**Task**: Complete bounded MCP control and scoped acceptance
**Branch**: `master`

### Summary

Completed the approved original MCP PRD: official stateless loopback transport, ten bounded local tools, DPAPI key, native settings and confirmed client configuration. Full desktop check, 184 tests, real audio, optimized SDK/UI acceptance and isolated staged all-target check passed. Archived only this task; AGENTS.md remains a local edit by explicit instruction. Preserved parallel changes. Next candidate: the unstarted metadata-editor task; Q01-Q03 decisions were verified before intake.

### Main Changes

- Detailed change bullets were not supplied; see the summary above.

### Git Commits

| Hash | Message |
|------|---------|
| `9180386` | (see git log) |

### Testing

- Validation was not recorded for this session.

### Status

[OK] **Completed**

### Next Steps

- None - task complete


## Session 31: Complete native UI localization acceptance

**Date**: 2026-11-21
**Task**: Complete native UI localization acceptance
**Branch**: `master`

### Summary

Implemented zh-CN/en-US runtime localization with 1284 catalog keys, stable identities, retained translated failures, CI guards and preserved input drafts. Strict Clippy and release builds passed; 199 unit tests and 2 required real-device integration tests passed. Final Light/Dark captures each passed 59 stages, persisted restarts and four clean exits; idle render counters all zero. Task marked completed; shared working-tree changes remain uncommitted and unarchived. Evidence: .trellis/research/11-12-ui-localization/research/completion-20261121.md.

### Main Changes

- Detailed change bullets were not supplied; see the summary above.

### Git Commits

(No commits - planning session)

### Testing

- Validation was not recorded for this session.

### Status

[OK] **Completed**

### Next Steps

- None - task complete


## Session 32: 共享 UI 颜色定义收束完成

**Date**: 2026-11-21
**Task**: 共享 UI 颜色定义收束完成
**Branch**: `master`

### Summary

完成 11-21-shared-ui-colors：固定色/状态色/托盘调色板收束到 theme/tokens.rs，保留动态主题和用户歌词覆盖。196 单元 + 2 集成测试、默认/probe 严格 Clippy 和 release 构建通过；Light/Dark 各 59 阶段，4 次正常退出，14 项空闲渲染计数全零。证据见任务 research/completion.md、acceptance.json。保留已有未提交工作，未提交或归档。

### Main Changes

- Detailed change bullets were not supplied; see the summary above.

### Git Commits

(No commits - planning session)

### Testing

- Validation was not recorded for this session.

### Status

[OK] **Completed**

### Next Steps

- None - task complete


## Session 33: Download manager Release acceptance

**Date**: 2026-11-22
**Task**: Download manager Release acceptance
**Branch**: `master`

### Summary

Built the cached Release probe and passed local fixture downloads, catalog indexing, deduplication, failure-row deletion, disabled-entry visibility, and SPlayer-Next screenshot comparison. Archived the download-manager Trellis task.

### Main Changes

- Detailed change bullets were not supplied; see the summary above.

### Git Commits

| Hash | Message |
|------|---------|
| `d29aacc29e53159857c16817fa13327c7904c566` | (see git log) |
| `df74d342830bda1dd32d736dc4b1d5c60dc63aa8` | (see git log) |
| `1fc57120a89de5af527455409014f9338d020a0b` | (see git log) |
| `71ebbe63d4a7854273e8fbb04e306dc52fc0a622` | (see git log) |
| `487561559d927c450becc11e99771006ff3fde1b` | (see git log) |
| `f1d47f78bfc184b08525896211571de64013e8ce` | (see git log) |

### Testing

- Validation was not recorded for this session.

### Status

[OK] **Completed**

### Next Steps

- None - task complete


## Session 34: Cloud upload Release acceptance

**Date**: 2026-11-22
**Task**: Cloud upload Release acceptance
**Branch**: `master`

### Summary

Completed the 11-12-cloud-upload implementation. Release fixture acceptance passed 5 tests in the prior run; isolated Release desktop startup and background cloud-page capture passed. Recorded source-only SPlayer-Next UI comparison and the no-upstream-traffic limits. Archived the Trellis task as completed.

### Main Changes

- Detailed change bullets were not supplied; see the summary above.

### Git Commits

| Hash | Message |
|------|---------|
| `1a4d965` | (see git log) |
| `1a4e915` | (see git log) |
| `f844c72` | (see git log) |

### Testing

- Validation was not recorded for this session.

### Status

[OK] **Completed**

### Next Steps

- None - task complete


## Session 35: Complete CUE sheet support acceptance

**Date**: 2026-11-22
**Task**: Complete CUE sheet support acceptance
**Branch**: `master`

### Summary

Release CUE range PCM and cross-restart persistence acceptance passed; task archived.

### Main Changes

- Detailed change bullets were not supplied; see the summary above.

### Git Commits

| Hash | Message |
|------|---------|
| `5dcb6ff` | (see git log) |

### Testing

- Validation was not recorded for this session.

### Status

[OK] **Completed**

### Next Steps

- None - task complete


## Session 36: GPUI 在线 DTO 收敛
<!-- trellis-session: v=3 fp=3c2df81ae90b1963 -->

**Date**: 2026-11-24
**Task**: GPUI 在线 DTO 收敛
**Branch**: `master`

### Summary

移除 NCM browse、collection、favorites 和 account 的 UI 镜像 DTO，直接使用 sumi-app 类型并记录验证结果。软件尚未发布，因此内部接口重构不保留旧结构兼容。
Topics: [.trellis/research/11-24-gpui-structural-audit.md](../../research/11-24-gpui-structural-audit.md), [.trellis/research/11-24-gpui-structural-audit/online-features.md](../../research/11-24-gpui-structural-audit/online-features.md)

### Main Changes

- ncm.rs 改为重导出服务类型，呈现行为收敛到 UI 自由函数并移除逐字段转换。
- collection、favorites 和 account 数据层改为直接使用服务 DTO；同步更新镜像 DTO 审查状态。

### Git Commits

(No associated commits)

### Testing

- cargo check -p sumi-desktop-gpui 通过。
- cargo test -p sumi-desktop-gpui 通过，215 passed、6 ignored。

### Next Steps

- 继续处理 GPUI 结构审查中尚未修复的高优先级问题。


## Session 37: GPUI 在线队列收敛
<!-- trellis-session: v=3 fp=748d3df46f6c5b81 -->

**Date**: 2026-11-24
**Task**: GPUI 在线队列收敛
**Branch**: `master`

### Summary

收敛在线播放全部与批量入队的账号校验和错误反馈，删除重复的准备状态字段，并将在线行菜单 Entry 快照改为打开菜单时构造。更新结构审查进度。验证时修正封面缓存重试测试对状态删除与通知发布先后顺序的竞态断言。
Topics: [.trellis/research/11-24-gpui-structural-audit/online-features.md](../../research/11-24-gpui-structural-audit/online-features.md)

### Main Changes

- OnlineView::play_all 传递详情加载时的账号身份和版本，忽略已切换 collection 或账号的过期错误反馈。
- 统一在线播放错误提示，移除 action_error 页面横幅和 preparing 布尔状态，直接以 Task 句柄表示准备中。
- 封面缓存重试测试同时等待通知及过期状态，避免检查落在状态更新早于事件发布的窗口。

### Git Commits

(No associated commits)

### Testing

- cargo test -p sumi-desktop-gpui：215 passed，0 failed，6 ignored。
- cargo fmt -p sumi-desktop-gpui -- --check：通过；git diff --check：通过。
- cargo fmt --all -- --check：未通过，差异位于本次未触及的 audio-server 与 sumi-app 文件。

### Next Steps

- 继续按切片审查剩余已记录问题。


## Session 38: GPUI 远程封面服务边界收敛
<!-- trellis-session: v=3 fp=ce26ff372cda9c52 -->

**Date**: 2026-11-24
**Task**: GPUI 远程封面服务边界收敛
**Branch**: `master`

### Summary

将 UI 内的独立远程封面 HTTP 客户端迁入 AppServices::assets().remote_cover，共享请求解析、客户端、地址校验和大小/超时处理；下载元数据复用响应读取逻辑，同时保留 NCM CDN 和重定向策略。更新在线功能审查与 GPUI 规范。
Topics: [.trellis/research/11-24-gpui-structural-audit/online-features.md](../../research/11-24-gpui-structural-audit/online-features.md), [.trellis/spec/frontend/gpui-native.md](../../spec/frontend/gpui-native.md)

### Main Changes

- CoverCache 在线程中通过 Ticket::blocking_result 调用服务，元数据候选通过异步 Ticket 获取；删除 UI 的 remote_artwork.rs，并将 reqwest 移为 dev-dependency。
- 封面请求限制为无凭证 HTTP(S) 公网地址、禁用重定向、RequestBuilder 12 秒超时和 16 MiB 上限；下载元数据继续执行 NCM CDN 校验及 5 MiB 嵌入封面校验。

### Git Commits

(No associated commits)

### Testing

- cargo test -p sumi-app：813 passed、5 ignored；stretch_candidate 5 passed；stretch_delivery 10 passed。
- cargo test -p sumi-desktop-gpui：215 passed、6 ignored。
- cargo fmt -p sumi-app -p sumi-desktop-gpui -- --check 与 git diff --check 均通过。

### Next Steps

- 继续处理 GPUI 结构审查中未修复的问题。


## Session 39: 每日推荐菜单与过期快照收敛
<!-- trellis-session: v=3 fp=586de128e6a6e013 -->

**Date**: 2026-11-24
**Task**: 每日推荐菜单与过期快照收敛
**Branch**: `master`

### Summary

每日推荐保留队列专属菜单语义，共用曲目菜单的剪贴板规则并集中账号版本/日期快照校验。复核修正审计中关于非 NCM 分享链接可达的错误描述。
Topics: [.trellis/research/11-24-gpui-structural-audit/online-features.md](../../research/11-24-gpui-structural-audit/online-features.md)

### Main Changes

- 引入 DailyIdentity/DailySnapshot 和共用 clipboard_value；每日推荐行菜单改为可读的独立构建方法。

### Git Commits

(No associated commits)

### Testing

- cargo test -p sumi-desktop-gpui：217 passed、6 ignored；daily snapshot targeted test passed；cargo fmt package check、git diff --check passed。

### Next Steps

- 继续复核 online-features.md 的 cloud/upload 发现。


## Session 40: 每日推荐菜单与云盘上传状态收敛
<!-- trellis-session: v=3 fp=61fa2d7694492257 -->

**Date**: 2026-11-24
**Task**: 每日推荐菜单与云盘上传状态收敛
**Branch**: `master`

### Summary

集中每日推荐行菜单的账号/日期快照校验并复用共享剪贴板规则。重构云盘上传快照与轮询，修正错误丢弃、行按钮重复、不可达大小分支和无条件重绘；复核纠正非 NCM 分享链接风险判断。
Topics: [.trellis/research/11-24-gpui-structural-audit/online-features.md](../../research/11-24-gpui-structural-audit/online-features.md)

### Main Changes

- 增加 DailyIdentity/DailySnapshot、曲目菜单剪贴板值函数和云盘上传 RowProgress 快照；空闲等待 watch，传输中采样并按变化通知。

### Git Commits

(No associated commits)

### Testing

- cargo test -p sumi-app -p sumi-desktop-gpui：sumi-app 814 passed/5 ignored，stretch suites 15 passed；GPUI 218 passed/6 ignored。格式、diff 检查和双语 locale JSON 校验通过。

### Next Steps

- 继续处理 GPUI 结构审查中未修复的条目。


## Session 41: 复核每日推荐与云盘上传快照
<!-- trellis-session: v=3 fp=6f262a884cf6a07b -->

**Date**: 2026-11-24
**Task**: 复核每日推荐与云盘上传快照
**Branch**: `master`

### Summary

复核先前的结构修复并发现两处状态身份不够精确：每日推荐按账号和日期无法区分同日刷新前后的结果，云盘 UI 又拆分保存服务已聚合的行与进度。改为以不可变推荐数据实例校验过期菜单，并让 UI 直接保存 RowProgress 快照。定向及联合测试通过，记录同步到审计条目。
Topics: [.trellis/research/11-24-gpui-structural-audit/online-features.md](../../research/11-24-gpui-structural-audit/online-features.md)

### Main Changes

- 每日推荐菜单与播放回执绑定到确切的 Arc 推荐数据实例，拒绝同账号同日刷新前的过期行号。
- 云盘上传 UI 统一保存服务 RowProgress 快照，去除 rows 与进度 HashMap 的重复投影状态。

### Git Commits

(No associated commits)

### Testing

- cargo test -p sumi-app -p sumi-desktop-gpui：sumi-app 814 passed、5 ignored；GPUI 218 passed、6 ignored；stretch 集成 15 passed。
- 目标包 cargo fmt -- --check 与 git diff --check 通过。

### Next Steps

- 继续按 online-features.md 复核剩余条目。


## Session 42: GPUI结构审查修复继续
<!-- trellis-session: v=3 fp=f51a33b9c7ac2bde -->

**Date**: 2026-11-24
**Task**: GPUI结构审查修复继续
**Branch**: `master`

### Summary

继续整份 GPUI 结构审查修复。用户明确要求根因级重构，且非必要不新增测试；若必须新增，先覆盖边界和失败条件并在旧实现上确认失败，再改实现。已从设置偏好移除无消费方字体项、删除永久禁用/无事件占位 UI，并把设置类别从整数索引改成语义枚举。其他专项代理继续歌词、client/model 与平台生命周期切片。
Topics: [.trellis/spec/frontend/gpui-native.md](../../spec/frontend/gpui-native.md)

### Main Changes

- 已更新 GPUI 测试规则并开始设置分类及占位 UI 重构。

### Git Commits

(No associated commits)

### Testing

- 并行编译被共享工作区中各专项未收敛的类型变更阻塞，待修改完成后串行验证。

### Next Steps

- 继续完成整份审查中的待处理项，合并各专项后顺序验证并更新审查记录。


## Session 43: 修正 Rust 缓存磁盘边界
<!-- trellis-session: v=3 fp=c47d7eeb2cc62cf2 -->

**Date**: 2026-11-25
**Task**: 修正 Rust 缓存磁盘边界
**Branch**: `master`

### Summary

根据业主更正收窄 AGENTS.md 的磁盘边界：允许必要的开发工具与 Codex 记忆位于其他盘，Rust 构建缓存和产物仍固定在项目盘。同步更新 GPUI 规范中的规则入口。
Topics: [.trellis/spec/frontend/gpui-native.md](../../spec/frontend/gpui-native.md)

### Main Changes

- 更新仓库 AGENTS.md 和 GPUI 规范，保持 Cargo 包装脚本对 CARGO_HOME、target 与构建临时目录的仓库内约束。

### Git Commits

(No associated commits)

### Testing

- PowerShell 校验两份 locale JSON 均可解析且 1297 个键一致；git diff --check 通过。


## Session 44: GPUI平台刷新通道续接
<!-- trellis-session: v=3 fp=1888d5905c8bb004 -->

**Date**: 2026-11-25
**Task**: GPUI平台刷新通道续接
**Branch**: `master`

### Summary

继续 11-24 GPUI 结构审查，完成平台刷新唤醒与请求队列解耦。独立复核未发现并发丢刷新，GPUI 与 sumi-app 测试通过；整份审查与 Windows 原生验收仍未完成。
Topics: [.trellis/research/11-24-gpui-structural-audit.md](../../research/11-24-gpui-structural-audit.md), [.trellis/research/11-24-gpui-structural-audit/platform-lifecycle.md](../../research/11-24-gpui-structural-audit/platform-lifecycle.md)

### Main Changes

- 以独立容量为 1 的 wake channel 承载刷新 dirty bits，NativeOwner 用 tokio::select! 等待刷新与一般消息。
- 添加刷新合并、请求队列满和消费期间再次刷新的边界测试，并扩展 owner/native/SMTC 消息发送方到分离通道后的类型。

### Git Commits

(No associated commits)

### Testing

- cargo check --all-targets -p sumi-desktop-gpui 通过。
- cargo test -p sumi-desktop-gpui：224 passed，6 ignored。
- cargo test -p sumi-app：814 passed、5 ignored；stretch candidate 5 passed，stretch delivery 10 passed。
- 目标包格式检查、1297-key locale 检查与 git diff --check 通过。

### Next Steps

- 继续整份审查，优先复核设置搜索中非当前分类动态行状态可能陈旧的问题；Windows 原生托盘/SMTC 验收仍待完成。


## Session 45: 修复设置搜索可见性并通过 GPUI release gate
<!-- trellis-session: v=3 fp=ab5f0bf6282f1570 -->

**Date**: 2026-11-25
**Task**: 修复设置搜索可见性并通过 GPUI release gate
**Branch**: `master`

### Summary

继续整份 GPUI 结构审查。刷新通道已独立复核；设置搜索现在按当前偏好判断条件行的可见性和导航目标。GPUI release gate 与两项原生 integration 通过，审查和原生托盘视觉验收仍待继续。
Topics: [.trellis/research/11-24-gpui-structural-audit.md](../../research/11-24-gpui-structural-audit.md), [.trellis/research/11-24-gpui-structural-audit/settings-preferences.md](../../research/11-24-gpui-structural-audit/settings-preferences.md), [.trellis/spec/frontend/gpui-native.md](../../spec/frontend/gpui-native.md)

### Main Changes

- 为搜索索引保存语义可见条件，内容行过滤与搜索目标跳转共享最新偏好快照，覆盖频谱、自定义主题、进度提示及桌面歌词蒙层。
- 清理 release Clippy 报出的四处冗余 clone、借用与测试初始化写法。

### Git Commits

(No associated commits)

### Testing

- 先加搜索目标的可见性回归用例，旧索引结构无法表达动态条件；实现后定向测试通过。
- GPUI debug 全量测试 225 passed、6 ignored；check --all-targets 通过。
- sumi-app 814 passed、5 ignored；stretch candidate 5 passed、stretch delivery 10 passed。
- build.cmd check 通过 locale、fmt、release 测试 225 passed/6 ignored、all-targets Clippy 与 release 二进制构建。
- build.cmd integration 两项通过；git diff --check、格式和 locale 检查通过。一次此前的并行 release 运行出现 queue revision 断言不匹配，随后目标测试隔离 6 次及最终标准 release 套件均通过。

### Next Steps

- 继续清理审查剩余结构项，优先评估设置搜索索引在语言变化时仍构建全部分类 UI 的副作用；Windows 原生托盘/SMTC 运行与视觉验收仍待执行。


## Session 46: GPUI 设置搜索元数据投影
<!-- trellis-session: v=3 fp=3ea01fdf3c252315 -->

**Date**: 2026-11-25
**Task**: GPUI 设置搜索元数据投影
**Branch**: `master`

### Summary

设置搜索索引现在以共享行元数据遍历未选分类，分类控件和自定义内容仅在当前页面构建。
Topics: [.trellis/research/11-24-gpui-structural-audit.md](../../research/11-24-gpui-structural-audit.md), [.trellis/spec/frontend/gpui-native.md](../../spec/frontend/gpui-native.md)

### Main Changes

- 为设置行和自定义块增加惰性内容构建，语言刷新以元数据模式索引其他分类。
- 将缓存预算和频谱宽度 slider 同步限制在当前页面构建中。

### Git Commits

(No associated commits)

### Testing

- cmd /c apps\desktop-gpui\scripts\build.cmd check: 227 passed, 6 ignored; Clippy all-targets 和 release build 通过。
- cmd /c apps\desktop-gpui\scripts\build.cmd integration: 2 passed。

### Next Steps

- 继续修复审查中共享订阅生命周期、对话框焦点样板和其他上帝对象等未完成切片；原生 Windows 验收仍待处理。


## Session 47: GPUI 复制歌词缩放测量复用
<!-- trellis-session: v=3 fp=df51a6cd5450c000 -->

**Date**: 2026-11-25
**Task**: GPUI 复制歌词缩放测量复用
**Branch**: `master`

### Summary

继续 11-24 GPUI 结构审查。复制歌词弹窗在非受限布局下复用基准排版测量，在受限窗口保留精确折行；GPUI release gate 通过。
Topics: [.trellis/research/11-24-gpui-structural-audit.md](../../research/11-24-gpui-structural-audit.md), [.trellis/research/11-24-gpui-structural-audit/lyrics-pipeline.md](../../research/11-24-gpui-structural-audit/lyrics-pipeline.md)

### Main Changes

- 缓存非受限动画中的逻辑行高，受限宽度变化时仍重新塑形。

### Git Commits

(No associated commits)

### Testing

- apps/desktop-gpui/scripts/build.cmd check：229 passed、6 ignored；locale、Clippy all-targets 和 release build 通过。

### Next Steps

- 继续处理共享订阅、对话框焦点和主要视图结构项；安排 Windows 原生验收。


## Session 48: 变速变调生产接入：保留重采样剩余输出源区间
<!-- trellis-session: v=3 fp=c141c171167281b2 -->

**Date**: 2026-11-25
**Task**: 变速变调生产接入：保留重采样剩余输出源区间
**Branch**: `master`

### Summary

开始阶段 2 的生产接入。在音频回调为每段重采样输出保留线性源帧区间，跨回调只按已消费前缀推进渲染时钟；生产 worker 与 seek、换曲、预载、AB 交接仍未实现。
Topics: [.trellis/research/11-12-speed-pitch-time-stretch/research/rust-worker-20261120/integration-boundaries.md](../../research/11-12-speed-pitch-time-stretch/research/rust-worker-20261120/integration-boundaries.md)

### Main Changes

- callback.rs 增加输出源区间记账，保留并清理与 resample_leftover 一致的映射。

### Git Commits

(No associated commits)

### Testing

- sumi-app callback 单测 48/48 通过。
- sumi-app lib/tests 严格 Clippy 通过。
- 修改文件 rustfmt 检查通过。
- cargo fmt --all --check 被既有 apps/audio-server 格式差异阻塞。

### Next Steps

- 实现生产 worker 的身份、窗口输入及回调消费交接，并针对 seek、预载、AB 与 gapless 建立回归。
