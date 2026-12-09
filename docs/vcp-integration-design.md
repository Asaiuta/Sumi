# Sumi 接入 VCP 生态

2026-12-08 · 第一方音乐节点

Sumi 主动连接用户配置的 VCPToolBox，向 Agent 注册 `SumiMusicController`，提供曲库检索、队列和播放控制。实际播放发生在运行 Sumi 的设备上。

## 配置

1. 在「设置 → AI 集成 → VCP」输入 Toolbox 地址与 `VCP_Key`，启用节点，然后选择「保存并应用」。这会开启只读访问。按需打开控播或替换队列权限。
2. 在 Sumi 中复制 Agent 占位符，将它加入目标 Agent 的提示词。默认是 `{{VCPSumiMusicController}}`。多台设备连接同一个 Toolbox 时，用不同的工具名后缀。
3. 让 Agent 查询 Sumi 的当前播放状态，确认完整调用链路。节点显示「已发送工具注册」表示注册消息已发出。Toolbox 上的代理或网关应转发 WebSocket Upgrade。

## 上游依据

| 源码证据 | 对方案的影响 |
|---|---|
| VCPToolBox `b4afaaa` 的分布式通道仍接收 `register_tools`，以 `execute_tool` 分发，按连接与 `requestId` 接收 `tool_result`。注册分支未发送注册回执。 | 使用上游既有分布式协议。设置页以「已连接，已发送注册」描述本地状态，以真实状态查询验证工具可用。 [认证与通道](https://github.com/lioensky/VCPToolBox/blob/b4afaaadd40455005665ddfac01a65e183fe67cd/WebSocketServer.js#L215-L266) · [注册](https://github.com/lioensky/VCPToolBox/blob/b4afaaadd40455005665ddfac01a65e183fe67cd/WebSocketServer.js#L821-L844) · [派发与回执](https://github.com/lioensky/VCPToolBox/blob/b4afaaadd40455005665ddfac01a65e183fe67cd/WebSocketServer.js#L954-L1066) |
| VCPToolBox 以 manifest 的 `name` 为全局工具键。已有本地工具优先，同名分布式工具可被后接入节点接管。`capabilities.invocationCommands` 生成 `{{VCP<name>}}` 的说明。 | 使用 `SumiMusicController`。同一个 Toolbox 上的多台 Sumi 设备应配置稳定且不同的工具名，Agent 通过工具名选目标，节点显示名用于诊断。 [工具注册表](https://github.com/lioensky/VCPToolBox/blob/b4afaaadd40455005665ddfac01a65e183fe67cd/Plugin.js#L2188-L2220) · [提示词生成](https://github.com/lioensky/VCPToolBox/blob/b4afaaadd40455005665ddfac01a65e183fe67cd/Plugin.js#L1113-L1140) |
| VCPChat `8a7d665` 的点歌台仍注入 `{{VCPMusicController}}`，其分布式节点对 `MusicController` 有专用播放器逻辑。 | Sumi 通过自己的占位符进入指定 Agent 的提示词。VCPChat 内置点歌台和演出界面继续指向 VCPChat 播放器。 [VCPChat 提示词](https://github.com/lioensky/VCPChat/blob/8a7d665547f50abf318986636e917c7dee57cede/modules/ipc/chatHandlers.js#L1602-L1626) · [播放器调用](https://github.com/lioensky/VCPChat/blob/8a7d665547f50abf318986636e917c7dee57cede/VCPDistributedServer/VCPDistributedServer.js#L702-L739) |
| 上游已有使用 Streamable HTTP MCP 客户端的专用插件。当前检出的源码未提供可直接配置 Sumi 的通用导入实现。 | 若部署方已单独安装 MCP 适配器，可以独立验证同机接入。Sumi 的产品接入以支持本机或异机 Toolbox 的出站节点为主。 [上游 MCP 客户端示例](https://github.com/lioensky/VCPToolBox/blob/b4afaaadd40455005665ddfac01a65e183fe67cd/Plugin/DeedPage/DeedPage.js#L94-L126) |

## 模块和部署

```mermaid
flowchart LR
    chat["VCPChat 或其他 VCP 前端"] --> toolbox["VCPToolBox Agent 与工具注册表"]
    subgraph sumi["Sumi 桌面设备"]
        node["Sumi 第一方 VCP 节点"]
        host["桌面宿主与能力校验"]
        app["AppServices 播放、队列、曲库"]
        mcp["sumi-mcp"]
        node <-->|"有界进程消息"| host
        host --> app
        mcp --> app
    end
    node -->|"出站 WebSocket 建连与注册"| toolbox
    toolbox -.->|"同一连接下发工具调用"| node
    client["MCP 客户端"] -->|"本机 Streamable HTTP"| mcp
```

- `sumi-vcp` 负责 WebSocket、manifest 和子进程消息。桌面宿主以现有 Sumi 可执行文件的节点模式拉起独立进程，负责配置、密钥、权限、限流和回收。节点用私有管道请求操作。第一版固定启动 Sumi 自带节点，通用插件加载器属于后续项目。
- `sumi-application::application::control` 拥有外部播放命令、曲库 ID 校验、状态、曲目详情和有限错误投影。MCP 与 VCP 共用类型化的执行结果、队列行为和字段白名单，各自维护协议描述、鉴权、传输和响应字段映射。[应用层接口](../crates/sumi-application/src/application/control.rs) · [MCP 契约](../.trellis/spec/backend/mcp-control.md)
- 同机部署允许本机 `ws://`。Docker 或异机部署时填写 **从 Sumi 所在机器能够访问** 的 Toolbox 地址，异机使用带证书校验的 `wss://`。连接由 Sumi 发起，Sumi 本机服务端口保持 loopback，部署方无需把它转发到 Toolbox。

## 首版 Agent 接口

注册一个 VCP 工具，靠必填的 `command` 区分意图。manifest 提供 `name`、`pluginType`、`entryPoint`、`capabilities.invocationCommands`，每个命令写明参数、结果及副作用。配置指定 Agent 时使用 `{{VCPSumiMusicController}}`，多设备配置使用对应工具名生成的占位符。

节点注册 `synchronous` 类型。Toolbox 根据工具归属把参数交给节点，并在节点返回 `tool_result` 后完成 Agent 调用。[分布式派发](https://github.com/lioensky/VCPToolBox/blob/b4afaaadd40455005665ddfac01a65e183fe67cd/modules/pluginBridgeRegistry.js#L221-L245)

| VCP 命令 | 参数与行为 | 应用层接点 |
|---|---|---|
| `getPlaybackStatus` | 当前曲名、歌手、专辑、播放状态、进度和播放模式。 | `PlaybackService::snapshot` 的外部投影 |
| `searchSongs`、`getTrackDetails` | 搜索收录的本地曲目。返回不透明 `trackId`，用它读取详细标签、时长和音频参数。 | `search_control_tracks`、`control_track_details` |
| `getQueue` | 默认从当前项开始，按有效播放顺序分页。`limit` 默认 20、最大 50，继续读使用 `nextOffset`。 | `QueueService::control_page` |
| `resume`、`pause`、`stop`、`nextTrack`、`previousTrack`、`seek` | 控制现有播放。`seek` 使用毫秒，`nextTrack` 表示现在切歌。 | `PlaybackService` 与 `QueueService` |
| `addToQueue` | 按 `trackId` 追加到队尾，当前播放继续。 | `QueueService::enqueue_media` |
| `playNext` | 按 `trackId` 插入或移动到当前项之后。无当前项时放到队首。目标仅有当前项这一条时沿用队列规则，接受请求并保持原顺序。 | `QueueService::insert_media_next` |
| `replaceQueueAndPlay` | **替换整条队列后立即播放所选曲目**。使用独立授权，成功回执含 `queueReplaced`、`queuedCount` 和播放状态。 | `QueueService::replace_from_media` |

曲名匹配由搜索完成，多个候选时 Agent 依据歌手或专辑区分。执行命令只接受通过曲库验证的 `trackId`。VCP 参数按严格的命令类型转换，支持协议传入的数字字符串并校验范围。进度与时长统一为毫秒。读取队列和元数据只返回面向 Agent 的有限字段。

「找一首宇多田光的歌，安排下一首」可先调用 `searchSongs`，再用选中的 `trackId` 调用 `playNext`，最后用 `getQueue` 核对顺序。播放返回 `isLoading` 时用 `getPlaybackStatus` 确认最终状态。发生可能已落地的写入超时或断线时，先读队列与状态。

## 设置、授权和重连

| 项目 | 行为 |
|---|---|
| 设置 | 默认关闭。启用后允许读取状态、队列和曲库。「保存并应用」保存当前配置，启用时重连。 |
| 能力授权 | 分别控制「读取状态、曲库和队列」「控播和安排队列」「替换整条队列」。替换单独开启。能力变化先更新宿主的授权，再重连刷新 manifest。每次执行仍由宿主校验当前授权。 |
| 凭据 | Windows DPAPI 独立保护 Toolbox 的 `VCP_Key`，加密结果存于当前配置目录的 `vcp-private.json`。修改地址后需重新输入密钥。密钥仅由宿主通过私有管道交给子进程。上游握手格式把密钥放在 URL 路径中，反代日志应屏蔽该路径的密钥部分。 |
| 信任边界 | 控制请求来自配置绑定的 Toolbox。Agent 占位符用于发现和引导工具选择。上游这条通用分布式派发消息只有 `requestId`、`toolName`、`toolArgs`，因此首版的强制授权粒度是 Toolbox 连接和 Sumi 本地能力，不能从模型参数推断 Agent 身份。 |
| 生命周期 | 每次连接建立后重新注册。使用带抖动和上限的退避，UI 区分「连接中」「注册已发送」「重试中」。上游拒绝认证时可能直接断开连接，界面按可观察的握手结果报告错误，把明确的认证响应与普通连接中断区分开。停用或退出时停收新请求，由宿主排空已经接纳的操作并回收子进程。 |
| 截止与重放 | WebSocket 请求上限 64 KiB，响应和管道帧上限 256 KiB，并发上限 4。节点等待回执最多 12 秒，宿主继续追踪已接纳操作的终态。以连接代次和调用 ID 关联回执。重连会重新注册，已经发出的写入不会重放。上游 `cancelTool` 协商属于后续扩展。[上游取消契约](https://github.com/lioensky/VCPToolBox/blob/b4afaaadd40455005665ddfac01a65e183fe67cd/docs/DISTRIBUTED_ARCHITECTURE.md#L865-L878) |

## 后续生态能力

1. **按需读取音乐信息。** 为 VCP 增加 `getLyrics`、`getArtworkInfo`、`getLibraryOverview`、`listPlaylists` 时，复用 MCP Resources 已有的数据投影。首批封面结果可提供可用性和类型，图像内容通过真实 Toolbox 和 VCPChat 的多模态渲染联调后再定。歌词按次返回，包含有界文本与截断标记。
2. **VCPChat 音乐卡片。** 若需要在 VCPChat 里直接显示并操作 Sumi，给卡片增加明确的播放目标选择，使用 Sumi 插件读状态和控播。聊天调用的首版路径只要求 Toolbox 注册成功。
3. **收藏与智能扩展。** 歌单写入、在线搜索、相似曲目和音频分析按各自的授权与应用服务评审。批量曲库同步是单独功能，默认的 Agent 工作流使用有界搜索与分页。

## 验收

- 本地 WebSocket fixture 验证权限决定的 manifest、重复请求抑制及重连后的回执关联。
- 使用上游 `b4afaaa` 的原始 WebSocket 模块和测试注册表，拉起隔离资料目录的 Sumi Release 后验证状态、搜索、详情、追加、下一首、替换授权、真实音频播放和重连后队列保留。
- 完整 Toolbox Agent 推理、VCPChat 界面交互及异机 TLS 现场连接待验收。
