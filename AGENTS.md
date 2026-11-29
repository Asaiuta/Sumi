<!-- TRELLIS:START -->
# mini-trellis

This project uses mini-trellis as a memory layer. Working knowledge lives under `.trellis/`:

- `.trellis/spec/` — durable contracts (short markdown; read `index.md` first)
- `.trellis/research/` — topic inbox (`<topic>.md`; `README.md` is not a topic)
- `.trellis/workspace/` — per-developer journals

Record a session with `/mini-trellis:remember` (Claude/OpenCode), `/mini-trellis-remember` (Pi/OMP/Kiro/Antigravity/Droid), `$mini-trellis-remember` (Codex/ZCode), or the `mini-trellis-remember` skill (Cursor and DeepSeek Harness). When earlier decisions or relevant project rules are needed, use `mini-trellis mem recall "<topic or path>"`; expand evidence with `mini-trellis mem read "<ref>"`. No search is required for unrelated work. Promote lasting boundaries into spec with `mini-trellis-update-spec`.

When the user confirms or corrects a project rule, save it through remember even without an explicit “remember” request, unless they ask not to save. An agreed future policy is recorded as agreed, not implemented. Also record reusable findings or a useful session/compact handoff. Questions, reviews, ordinary edits and unconfirmed proposals need no new record. New installs write notes without an automatic git commit; use `mini-trellis doctor` to check host wiring and `mini-trellis refresh --dry-run` before refreshing assets.

Keep one current rule in the document that already owns it. Preserve conditions with their rules: “when X, do not Y” must not become “never Y.” Unconfirmed scope, exceptions, and implementation choices stay open or are labeled as inference, not added to the contract.

For a confirmed update, use remember to edit the existing topic, verify the saved section once, record the journal link, and check the new entry/index row. Complete these authorized steps in the same turn without asking again between writes. Reuse returned file contents while unchanged instead of repeating reads. Journal-only success is not topic success; report partial writes accurately. New notes follow the requested or discussion language; updates preserve the document language.

For a memory-only update, reply with one short sentence using actual topic and journal Markdown links; expand for conflicts or partial writes. In a development task, include the links briefly with the requested result. Update affected README/docs/spec/research descriptions, including stale implementation status, in the same turn as the code. This maintenance needs no separate remember request or new journal entry.

When recall excerpts already answer the question with source and qualifiers, cite them and stop. Expand only missing context; do not repeat a lookup or fall back to dialogue-only `search` merely to reconfirm sufficient evidence.

Use project knowledge or supply Markdown/text exports when working with earlier ZCode, Kiro, OMP, or Antigravity conversations. To organize selected past sessions or supplied exports into project knowledge, use `mini-trellis-session-insight`, update existing documents, and preserve sources.

mini-trellis does not create or drive tasks.

Managed by mini-trellis. Edits outside this block are preserved.
<!-- TRELLIS:END -->

## Development tools and Rust build cache

- 必要的编程工具、语言工具链和 Codex 记忆可以位于其他盘；使用这些工具不等于把项目构建缓存移出仓库。
- Rust 编译缓存和产物必须保留在 `D:\AI\AudioPlayer` 内，包括 `target/`、Cargo home、自定义 `CARGO_TARGET_DIR`，以及 Rust 构建和测试使用的临时目录。不得因磁盘不足将这些目录改到其他盘。
- Rust 构建和测试需要临时目录时，通过仓库脚本使用进程级路径，不修改全局环境变量。
- 空间不足时，只核对仓库内有明确归属的可再生产物，并保留其他并行会话的数据。无法在仓库内继续时，说明阻塞，不得迁移 Rust 编译缓存。
- 为当前任务创建的独立构建目录，应在测试或验收完成后清理，不长期保留。清理前核对目录归属，不删除共享 `target/` 或其他并行会话仍在使用的数据。
- 同一 Git 仓库的主 checkout 与 linked worktree 共用主 checkout 下的 `target/`，使用 `scripts/cargo.ps1` 执行所有手动 Cargo 命令，避免 Cargo home 路径不同导致依赖源码路径和指纹切换。
- 项目 Cargo home 和临时目录由仓库脚本设置到主 checkout 的 `.tmp/cargo-home` 和 `.tmp/cargo-temp`，不要直接运行 Cargo 绕过包装脚本。
- 自定义 target 目录必须位于仓库内。CPU 特定的构建变体继续使用独立子目录，避免复用不兼容的编译产物。
- `.tmp/cargo-home` 是新的仓库本地缓存。需要私有 registry 配置或凭据时，在该目录中配置。
