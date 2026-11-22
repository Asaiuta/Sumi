<!-- TRELLIS:START -->
# Trellis Instructions

These instructions are for AI assistants working in this project.

This project is managed by Trellis. The working knowledge you need lives under `.trellis/`:

- `.trellis/workflow.md` — development phases, when to create tasks, skill routing
- `.trellis/spec/` — package- and layer-scoped coding guidelines (read before writing code in a given layer)
- `.trellis/workspace/` — per-developer journals and session traces
- `.trellis/tasks/` — active and archived tasks (PRDs, research, jsonl context)

If a Trellis command is available on your platform (e.g. `/trellis:finish-work`, `/trellis:continue`), prefer it over manual steps. Not every platform exposes every command.

If you're using Codex or another agent-capable tool, additional project-scoped helpers may live in:
- `.agents/skills/` — reusable Trellis skills
- `.codex/agents/` — optional custom subagents

Managed by Trellis. Edits outside this block are preserved; edits inside may be overwritten by a future `trellis update`.

<!-- TRELLIS:END -->

## Project filesystem boundary

- 禁止主动操作项目所在盘以外的其他盘：不得读取、写入、创建、复制、移动或清理其他盘的文件与目录。
- 构建目录、缓存、临时文件、测试 profile、截图及验证产物必须保留在 `D:\AI\AudioPlayer` 内；不得把磁盘不足当作跨盘操作的授权。
- 构建和测试进程需要临时目录时，将 `TEMP`、`TMP`、`CARGO_TARGET_DIR` 等相关路径限定到项目目录内，使用进程级设置，不修改全局环境。
- 空间不足时，只核对项目内有明确归属的可再生产物；保留其他并行会话的数据。无法在边界内继续时，说明阻塞，不得自行改用其他盘。

## Rust build cache

- 同一 Git 仓库的主 checkout 与 linked worktree 共用主 checkout 下的 `target/`，使用 `scripts/cargo.ps1` 执行所有手动 Cargo 命令，避免 Cargo home 路径不同导致依赖源码路径和指纹切换。
- 项目 Cargo home 和临时目录由仓库脚本设置到主 checkout 的 `.tmp/cargo-home` 和 `.tmp/cargo-temp`，不要直接运行 Cargo 绕过包装脚本或修改全局环境变量。
- 自定义 target 目录必须位于仓库内。CPU 特定的构建变体继续使用独立子目录，避免复用不兼容的编译产物。
- `.tmp/cargo-home` 是新的仓库本地缓存。需要私有 registry 配置或凭据时，在该目录中配置。
