# MCP 控制服务

父任务 `11-12-splayer-next-parity-closure`，差距域 #16，P3。
核验依据：父任务 `research/gap-verification-20261112.md` §16。状态 planning，创建任务不代表批准实现。

## 目标

提供 MCP 控制服务，让外部 Agent 能查询播放状态并控制播放。

## 现状（2026-11-12 工作树快照）

- 零实现；`Cargo.lock` 没有 MCP SDK。
- 桌面端没有任何监听端口；唯一的 HTTP 面是可选的 audio-server，桌面既不构建也不启动它。
- 工具可以直接调用 `lyne-app` 的 typed service，不必依赖插件宿主，可与插件任务解耦先做。

## 需求

- R1 进程内 loopback MCP 监听与协议实现；**默认关闭**。
- R2 独立的 access key，不复用任何其他令牌。
- R3 会话、请求、结果的上限。
- R4 工具白名单：状态、播放控制、有界搜索、按不透明 ID 播放。
- R5 写操作审计。
- R6 设置 UI 与客户端配置注入；解锁设置页对应分类（AI 集成）。
- R7 关闭功能或退出应用时无残留端口。
- R8 与 VCPToolBox 分布式节点控制路径的关系（承接已归档的 `07-19-vcp-toolbox-distributed-plugin`）：
  共用工具语义，或明确二选一。

## 验收标准

- [x] MCP 客户端可连接、列出工具、查询状态并控制播放（fixture 客户端实测）。
- [x] 未授权请求被拒绝；会话与结果上限生效。
- [x] 关闭功能或退出应用后端口释放。
- [x] 默认关闭，开启需用户明确操作。

## 依赖与风险

- 这会打破"桌面无本地监听"的现状，安全面需要评审。
- key 管理与会话资源的有界性。
- 估计 M–L。

## 历史参考

`research/legacy-07-31-plugin-ecosystem-mcp/`、`research/legacy-07-19-vcp-toolbox-distributed-plugin/`。
参考实现：SPlayer-Next 的 MCP 有界会话。

## 2026-11-20 implementation approval

The user explicitly selected the original PRD local control loop. Reference-only
extensions are listed in design.md; they do not block this agreed scope. Client
configuration injection remains explicit user-confirmed behavior. VCP retains its
separate transport task and can reuse the typed tool semantics.

## 2026-11-20 acceptance

Original PRD complete. See `research/completion-20261120.md` for test exits,
official SDK interoperability, optimized native captures, shutdown receipts and
explicit visual/performance evidence limits. Full desktop check exited 0; no
commit or archive is implied by functional completion.
