# 代码品味与维护成本审查

日期：2026-12-01。对象：`D:\AI\AudioPlayer` 当前工作区，包含未提交修改。T1–T30 的职责重构和定向验证已完成；本轮 T31–T39 的职责重构和定向验证也已完成，结果见下。历史问题证据保留各轮重构前源码定位，当前职责落点以实施栏为准。

**审查重点：代码能否让维护者用较少概念理解行为，并将一次业务变化限制在少数明确的职责内。发现 bug 不是认定坏味道的前提，测试通过也不能证明设计简洁。**

上一版将异常路径、CI 和回归测试放在中心，偏离了这次审查目的。本版重写为职责、重复、抽象、表达和状态建模的评价。原结果保存在本机 [原始附录](../.tmp/code-smell-audit-20261201/initial-bug-oriented-report.md)，供追溯使用。

## 本轮职责重构：T31–T39

用户补充的九项继续按所有权和变化原因处理。T31–T39 已完成职责重构、定向验证和最终调用方编译。共享工作区的另一会话同时将 `sumi-app` / `audio-server` 更名为 `sumi-application` / `api-server`，本轮沿用新路径；该包迁移不计为本轮重构成果。

| 项 | 原有维护成本 | 本轮职责边界 |
| --- | --- | --- |
| T31 · 高：曲库页面协调器集中 | [重构前 LibraryView](../.tmp/code-taste-sixth-20261201/baseline/apps/desktop-gpui/src/library/mod.rs) 同时拥有路由、过滤、文件夹、选择、拖拽与数据刷新。 | [LibraryView](../apps/desktop-gpui/src/library/mod.rs) 负责路由、标题、布局与实体协调；[Tracks](../apps/desktop-gpui/src/library/tracks/mod.rs) 拥有搜索/虚拟行/选择/拖拽及批量操作，[FolderBrowser](../apps/desktop-gpui/src/library/folders.rs) 拥有树与路径交互，[Source](../apps/desktop-gpui/src/library/playlist/source.rs) 拥有歌单读取和目录投影。路由配置、隐藏和恢复为明确操作；弹层状态归 Tracks，页面负责挂载。 |
| T32 · 高：本地扫描贯穿整条流水线 | [重构前扫描](../.tmp/code-taste-sixth-20261201/baseline/crates/sumi-app/src/application/analysis/library_worker.rs) 混合遍历、CUE、探测、封面、写库与收尾。 | [协调层](../crates/sumi-application/src/application/analysis/library_worker.rs) 拥有线程、背压、进度、全部 join 与最终发布；discovery 发现路径，ProbeContext 只读取快照并准备媒体/封面，cue 只准备 CUE 结果，writer 在取消屏障与版本复核后批量提交。运行时对账留在协调层。 |
| T33 · 中高：WebSocket 会话跨分支状态 | [重构前会话](../.tmp/code-taste-sixth-20261201/baseline/apps/audio-server/src/server/ws_handlers.rs) 在同一循环处理连接、事件、设置、滞后恢复与遥测。 | [Connection](../apps/api-server/src/server/ws_handlers/session.rs) 拥有连接与收发寿命；ApplicationEvents 拥有事件投影和有界恢复；TelemetryFeed 拥有定时器、空闲降频和增量状态。事件通过具名 Update 请求重置预加载提示；发送成功后才记交付计数。 |
| T34 · 中：playback 聚合多个业务域 | [旧 library_domain_handlers](../.tmp/code-taste-sixth-20261201/baseline/apps/audio-server/src/server/playback/library_domain_handlers.rs) 混合分析、历史、曲库、歌单、资产和扫描。 | [server](../apps/api-server/src/server.rs) 直接注册 analysis、assets、library、listening、local_playlists；各域拥有请求类型及路由声明。playback 保留播放、输出与队列。删除旧聚合文件和转发入口，137 个方法/路径声明集合保持一致。 |
| T35 · 中：搜索借页面构造提取元数据 | [旧设置构造](../.tmp/code-taste-sixth-20261201/baseline/apps/desktop-gpui/src/settings/mod.rs) 依赖隐式 SearchMetadataMode。 | [Setting](../apps/desktop-gpui/src/settings/descriptors.rs) 是类别、文案、父项、可见性与可用性的单一事实；各类别声明后同时供 UI 与搜索消费。[SearchIndex](../apps/desktop-gpui/src/settings/search.rs) 只读取描述并处理语言/动态变化；当前类别才构造控件。不再切换模式重跑隐藏页面。 |
| T36 · 中：元数据匹配混合 UI 与准备流程 | [重构前 matching](../.tmp/code-taste-seventh-20261201/baseline/apps/desktop-gpui/src/metadata_editor/matching.rs) 同时绘制、请求、排序、准备资产和改草稿。 | [匹配协调器](../apps/desktop-gpui/src/metadata_editor/matching.rs) 只协调编辑器任务和过期结果；candidate 拥有具名匹配目标/排序规则，search 返回绑定账号的候选集合，preparation 返回完整已验证 Patch，view 负责展示。Draft 拥有相对原字段的合并语义。 |
| T37 · 中：曲库数据库混合视图规则 | SQL/行映射/缓存与 Unicode 搜索、排序、文件夹、分组及读取策略交织。 | [数据库](../crates/sumi-application/src/app_database/library_media.rs) 只拥有 SQL、原始事实、事务和 revision 缓存；[library_catalog](../crates/sumi-application/src/library_catalog.rs) 拥有路径/文件夹/查询/分组规则；[应用读取](../crates/sumi-application/src/application/library/catalog.rs) 选择直接分页或完整快照。保留可见性 SQL、页快照一致性与冷缓存流式汇总，删除旧数据库视图 API。 |
| T38 · 中：音频线程混合两套生命周期 | 输出设备/watchdog/停放流与活动/待切换流式会话、延迟安装、producer 回收共用运行时对象。 | [OutputController](../crates/sumi-application/src/player/audio_thread/output.rs) 拥有设备/协商/停放流/watchdog；[StreamingSessions](../crates/sumi-application/src/player/audio_thread/sessions.rs) 拥有活动/待切换会话、延迟安装、发布重试及 producer 回收。[主循环](../crates/sumi-application/src/player/audio_thread.rs) 协调命令与关闭顺序，保持 publication 锁范围；删除始终 Continue 的启动返回值。 |
| T39 · 中：WASAPI 多条阅读路径混杂 | 样本编码、采样率候选、设备协商、worker、seek 与最终 noise shaping 混在大型实现中。 | [wasapi_output](../crates/sumi-application/src/wasapi_output.rs) 拥有命令、worker、握手与 seek 顺序；[device](../crates/sumi-application/src/wasapi_output/device.rs) 拥有设备/协商/端点，[conversion](../crates/sumi-application/src/wasapi_output/conversion.rs) 拥有重采样、剩余样本、noise shaper 与复用缓冲，[encoding](../crates/sumi-application/src/wasapi_output/encoding.rs) 明确 Float32/PCM 编码。移除无用包层和假平台实现。 |

本轮验证（测试用于验证行为边界，不作为设计评分）：

- `sumi-application` 定向组：78 通过、0 失败，覆盖本地扫描/CUE、调度取消与 join、数据库页/快照一致性、Unicode/CUE 投影、流式会话及 WASAPI。
- WASAPI 收尾补验：19 通过、0 失败，覆盖最后的协商返回值与平台边界简化；与应用 78 项组重叠，不合计为独立测试数。
- 桌面定向组：22 通过、0 失败、1 忽略；忽略项为既有 5 万行性能基准。覆盖歌单投影、文件夹/根管理、过滤、设置索引与候选准备。
- HTTP/WS 与迁移后环境配置：16 通过、0 失败。旧包名下较早的 15 项结果保留，和本组重叠，不重复计数。
- `sumi-application`、`sumi-api-server`、`sumi-desktop-gpui` 的 `--tests` 调用方检查通过，含 `native-probe`；MCP 依赖同步编译。
- 114 个设置项类别/定位键与 137 个 HTTP 方法/路径对照完整；翻译键检查通过。限定格式检查、差异空白与报告链接检查通过。

并行包迁移的服务端环境配置曾因两个解析函数仍为 crate 私有、默认 EQ helper 跨 crate 不可见而失败。已公开实际复用的解析函数，并直接读取 `EngineSettings::application_defaults()` 的 EQ 字段；没有复制解析规则或新增兼容入口。初次失败日志保留。曲库旧 100k 性能基准未重跑，本轮不宣称性能提升；raw facts 与旧完整投影 helper 的计时口径也不同。

本轮证据保存在 [T31–T35](../.tmp/code-taste-sixth-20261201/) 与 [T36–T39](../.tmp/code-taste-seventh-20261201/)；[最终验证清单](../.tmp/code-taste-seventh-20261201/validation.json)、[职责重构差异](../.tmp/code-taste-seventh-20261201/incremental.diff) 和 [当前文件哈希](../.tmp/code-taste-seventh-20261201/final-hashes.json) 覆盖 T31–T39。当前未做真实音频设备、上游请求或原生视觉验收，不以静态检查声称这些边界已经验证。

## 前轮职责重构：T26–T30

用户确认：文档规定不合理时可以废弃。以下按职责与维护成本判断；已有 spec 或测试固定了某种行为，不构成保留它的设计理由。更改时应直接迁移调用方并同步文档，不能把尚未实施的建议写成当前能力。

### T26 · 较高：跨平台评论仍属于网易云账号请求流程

**证据**：[ncm/comments.rs](../crates/sumi-application/src/application/ncm/comments.rs) 的 `NcmService::comments`（171）先进入 `self.perform(false, ...)`，闭包内部才在 173 行分流 QQ/酷狗。[ncm.rs](../crates/sumi-application/src/application/ncm.rs) 的执行器在 610–622 行读取网易云账号、cookie 和 revision，596 行无条件检查该 revision。[重构前 comments/providers.rs](../.tmp/code-taste-fifth-20261201/baseline/crates/sumi-app/src/application/ncm/comments/providers.rs)（25）实际只需要评论请求与分页参数，并不消费网易云账号上下文。

**维护成本**：公共评论业务的完成条件被网易云账号生命周期拥有。增加平台、调整评论取消或完成规则，必须理解本来无关的网易云执行器；把签名和 HTTP helper 移走并没有解除这条依赖。T9/T21 解决的是协议归属，本项是尚未处理的业务生命周期归属。

**建议边界**：评论域拥有跨平台请求、分页结果与任务完成；网易云分支负责其账号请求及点赞，QQ/酷狗分支使用各自协议。保留期限、关闭和取消约束，不增加通用供应商框架。结论来自实际调用链，未声称已运行切号复现。

### T27 · 中：歌词与封面失效被统一绑定到网易云账号

**证据**：[assets/lyrics.rs](../crates/sumi-application/src/application/assets/lyrics.rs) 的 `CurrentTrack`（19）在捕获时无条件保存网易云 revision（61），`check`（87）无条件比较；本地歌词、嵌入歌词和缓存均可走 `PreparedLyrics::Ready`，但最终仍通过同一个校验（440）。桌面 [service_adapter/reads.rs](../apps/desktop-gpui/src/service_adapter/reads.rs) 的 `account_changed`（229）调用 `metadata_changed(true)`；后者在 276 行开始清空歌词与封面并替换整条元数据请求，无论资产来源。

**维护成本**：曲目身份、歌词来源依赖和账号依赖被绑成一个失效条件。维护者要解释“本地文件歌词/封面为什么也依赖网易云切号”；新增独立供应商仍会继承这条隐含规则。应用端仅删一处 revision 比较还不够，桌面仍会取消并重建资产请求。

**建议边界**：曲目代际保护所有资产；账号校验仅约束实际使用该账号的来源请求，资产失效按其依赖决定。保留停止/关闭、曲目切换和手动歌词刷新各自的保护。[现有歌词契约](../.trellis/spec/backend/application-services.md)（363–380）确实要求统一 track/account 检查，桌面也有对应测试；应废弃其中无关来源的账号绑定并同步调整，而不是为了符合旧文档保留耦合。本项是设计契约收窄，不是宣称实现违约。

### T28 · 较高：同一个音质字段承载多套没有边界的词汇

**证据**：[online/quality.rs](../crates/sumi-application/src/application/online/quality.rs)（5）以 `standard/higher/exhigh/lossless/hires/...` 建立等级；[downloads/settings.rs](../crates/sumi-application/src/application/downloads/settings.rs)（121）也用该集合验证请求。[QQ 流解析](../crates/sumi-application/src/application/catalog/stream/qq.rs) 的候选（95）却返回 `lq/sq/hq/lossless/hi-res`，酷狗在 [stream/kugou.rs](../crates/sumi-application/src/application/catalog/stream/kugou.rs)（27）返回 `standard/higher/lossless/hires`。

[downloads/source.rs](../crates/sumi-application/src/application/downloads/source.rs)（55）直接转交供应商 `quality: String`；[worker.rs](../crates/sumi-application/src/application/downloads/worker.rs)（308）存入 `actual_quality`，[app_database/downloads.rs](../crates/sumi-application/src/app_database/downloads.rs)（329）继续写入文件索引。[local_files.rs](../crates/sumi-application/src/application/downloads/local_files.rs)（48、53）又按第一套词汇比较请求与文件质量。展示层 [downloads/view.rs](../apps/desktop-gpui/src/downloads/view.rs)（630）同样自行解释字符串。

**维护成本**：读到 `quality` 无法知道它是用户偏好、供应商档位还是显示名。每个消费者都必须记住来源与别名，词汇差异穿过解析、持久化、复用和 UI。这不是要求不同平台具有相同档位，也不是单纯缺一个字符串替换；维护成本来自没有明确的语义转换边界。

**建议边界**：明确用户请求、供应商返回事实和展示标签的区别；在供应商出口一次性转换为下载域可理解的质量类型，域内定义“是否满足请求”。保留各平台真实等级与降级规则，不把所有特色档位强排成假想的统一质量阶梯；UI 只选择文案。删除各消费端的别名猜测，存储编码留在持久化边界。

### T29 · 中：跨平台曲目绕回网易云的混合 Entry 模型

**证据**：[catalog/types.rs](../crates/sumi-application/src/application/catalog/types.rs)（174）已有明确的 `CatalogTrack` 与带供应商身份的关系引用；[ncm/browse.rs](../crates/sumi-application/src/application/ncm/browse.rs)（67）的 `Entry` 同时包含歌曲/合集的 `id + kind`、歌曲字段、合集计数、网易云数值艺人/专辑 ID，以及 vip/cloud 等字段。

网易云搜索先在 [native_operations.rs](../crates/sumi-application/src/application/ncm/native_operations.rs)（122、490）把 `Entry` 转成 `CatalogEntry`；桌面 [重构前 track_projection.rs](../.tmp/code-taste-fifth-20261201/baseline/apps/desktop-gpui/src/track_projection.rs)（19）又把曲目转回 `Entry`，其中艺人/专辑关系只保留网易云数值 ID（7、28、39）。跨平台详情也在 [online/data.rs](../apps/desktop-gpui/src/online/data.rs)（355）做这个转换；[online_playback.rs](../apps/desktop-gpui/src/online_playback.rs)（15）接受 `Vec<Entry>`，随后再次转成队列曲目。搜索选择合集甚至在 [search/mod.rs](../apps/desktop-gpui/src/search/mod.rs)（412）手工填空歌曲字段来构造合集 `Entry`。

**维护成本**：同一条曲目在几个形似但语义不同的模型间往返。改一个公共字段要检查两向投影及默认填充值；扩展平台关系导航还要先穿过仅接受网易云数值 ID 的模型。T16 消除了重复投影函数，但没有解决投影目标本身职责过宽的问题。

**建议边界**：公共曲目视图与操作使用明确的曲目模型，合集继续使用自己的模型；网易云专有属性留在明确的扩展数据中，供应商事实在边界单向投影。队列入口直接接收队列需要的曲目输入。不要仅将 `Entry` 改名搬目录，也不要为了一个字段再增加一层同形 DTO。

### T30 · 中：下载状态转换的知识散在服务、数据库和 worker 中

**证据**：[downloads/types.rs](../crates/sumi-application/src/application/downloads/types.rs)（90）并列暴露 `status`、`error`、进度、恢复信息与 publication。服务 [downloads/mod.rs](../crates/sumi-application/src/application/downloads/mod.rs)（196）解释暂停、取消、恢复、重试并直接改这些字段；数据库 [app_database/downloads.rs](../crates/sumi-application/src/app_database/downloads.rs) 在账号失效（105）、领取（262）、启动恢复（344）中决定失败/运行/排队转移；[worker.rs](../crates/sumi-application/src/application/downloads/worker.rs)（127）再解释完成、取消和失败。

同一账号不匹配决策在数据库的失效与领取路径重复。运行时 `Active.stop`（29）直接复用完整 `Status`，实际这里只需要“关闭后重新排队、暂停、取消”三种终止意图，类型却允许 Done/Failed/Downloading 等无关值。

**维护成本**：改变一次重试或恢复策略，需要同时核对 SQL 方法、控制入口和后台完成路径，字段清理靠手工保持一致。T5 已集中发布完成，T19 已移出文件验证；本项针对剩余生命周期规则，不重新拆已处理的发布/文件归属职责，也不因字段多就把整个任务塞进一个巨型枚举。

**建议边界**：下载域拥有具名状态转移、失败信息及窄的终止意图；服务编排文件/取消副作用，worker 报告结果。数据库仍在原事务内执行领取、容量、唯一性、generation 和完成索引约束，但通过同一领域规则决定合法转移，不能为“分层”拆开事务或新增通用状态机框架。

### 本轮实施落点与验证

上述证据保留审查时的设计与定位；以下为实施后的职责。没有为旧文档保留无关依赖，没有兼容入口或通用供应商/状态机框架。

| 项 | 当前实现与变化原因 |
| --- | --- |
| T26 | [comments.rs](../crates/sumi-application/src/application/comments.rs) 拥有跨平台评论分页、一次任务准入、取消和绝对期限；[NCM adapter](../crates/sumi-application/src/application/ncm/comments.rs) 仅拥有账号快照、SDK 与账号提交检查。QQ/酷狗读取不进入 NCM 控制通道；桌面换源、替换页和关窗取消旧读取，已接受的点赞变更独立完成。 |
| T27 | [歌词请求控制](../crates/sumi-application/src/application/assets/lyrics/request.rs) 在实际需要 NCM 在线歌词时才绑定账号；本地、内嵌、缓存、QQ/酷狗结果保持独立。[桌面读取](../apps/desktop-gpui/src/service_adapter/reads.rs) 按实际依赖失效歌词，账号变化不清空封面或轨道代际。每个控制对象只对应一次请求及其结果，重试创建新控制与歌词版本。 |
| T28 | [stream_quality.rs](../crates/sumi-application/src/stream_quality.rs) 区分用户偏好、供应商实际档位和满足关系；解析器输出具备供应商身份的质量事实，数据库编码、文件复用和 UI 直接消费类型。未知存储质量或供应商不匹配明确失败；NCM 特色偏好不能冒充 QQ/酷狗通用高档位。 |
| T29 | [catalog/types.rs](../crates/sumi-application/src/application/catalog/types.rs) 分离曲目与合集；NCM wire 单向投影到公共模型，歌曲页面、下载、排序、队列入口直接消费 `CatalogTrack`。删除混合 `Entry` 和 `track_projection` 往返层，保留完整供应商关系身份；合集反序列化复用构造校验。 |
| T30 | [DownloadJob](../crates/sumi-application/src/application/downloads/types.rs) 拥有领取、账号失效、恢复、重试、停止、失败和完成转移；`Failed { message }` 替代平行错误字段，`StopIntent` 只表达关闭/暂停/取消。服务执行副作用，worker 报告结果，数据库在原有事务内调用规则并维护容量、唯一性、generation 和完成索引。 |

验证只覆盖受影响职责和调用方：

- 应用定向组：95 通过、0 失败、1 忽略。忽略项是既有 `SUMI_DOWNLOAD_FORMATS` 外部音频容器夹具；没有运行该项。
- 歌词控制与合集反序列化收尾补验：19 通过、0 失败。该组与首组有重叠，不合计为独立测试数。
- `sumi-application`、HTTP server、GPUI 的 `--tests` 调用方检查通过，包含 `native-probe`；MCP 依赖同步编译通过。迁移过程前两次编译失败已修复，原日志保留。
- 桌面评论、资产读取、喜欢/日推、元数据匹配、排序/过滤、合集分页和下载入口：27 通过、0 失败、1 忽略；忽略项是既有 5 万行性能基准。

下载任务状态改用 tagged 对象，实际音质包含供应商，日推归档直接存储公共曲目模型；不保留旧内部记录读取兼容。此次验证不包含真实上游请求、音频设备或桌面视觉验收，没有运行全仓测试、提交 Git 或改变现有用户数据。实施前工作区基线与验证日志保存在 [本轮证据目录](../.tmp/code-taste-fifth-20261201/)。

未继续列入：元数据候选排序、UI 主按钮选择与后端允许动作的差异、供应商特有协议，以及文件发布恢复本身。当前没有足够证据把这些必要职责归为重复设计；文件长度与 Option 数量也不单独构成结论。

## 前轮职责重构

| 项 | 当前实现 |
| --- | --- |
| T1 | `config` 只拥有音频模型/规则；`environment` 解析进程输入；`application/options` 定义应用启动参数；`settings` 负责读写/恢复；`atomic_file` 负责通用文件发布；HTTP 参数归服务器。删除旧配置装配类型和旧方法。 |
| T2 | 范围、合法字符串解析与提交验证由领域规则拥有；环境/文件加载规范化，提交拒绝非法值。删除 `PersistentSettings` 的反向转换和 update 别名，快照使用单向 `AudioSettingsValues`。PCM 偏好不再隐式读取进程内存预算。 |
| T3 | `PlaybackPhaseTimestamps` 采样只依赖 SharedState，时长计算只依赖采样值；不再要求 AppState/数据库。 |
| T4 | 播放器拥有 gapless 身份转移及发布守卫；应用拥有队列数据库、快照和事件，锁顺序与发布窗口保留。 |
| T5 | 下载四个入口共用 `completion::complete_publication`，统一文件归属、来源登记、告警、终态和持久化。 |
| T6 | 队列准备/刷新使用具名身份，队列状态使用枚举；过期下载 URL 使用类型化结果。 |
| T7 | 展开传输/取消/超时的 select 分支，保留清晰的编排阶段。 |

T8–T12 已在追加实施中完成，见下节。全库依赖必要性和 UI 复杂状态仍不在已完成声明内。每轮实施前都保存了当前 dirty worktree 的本地 baseline，用它复核当轮增量。

## T1–T7 验证

- 应用库、HTTP 端、GPUI 端及测试目标编译检查通过（同时检查其 sumi-mcp 依赖），退出码 0。
- 围绕配置/设置、下载发布、诊断投影、gapless/队列身份及内存预算执行定向测试：103 通过、0 失败、1 项既有媒体格式测试因需要预生成素材而忽略。
- 应用运行时启动/持久化优先级/资源退出的 3 项测试通过，退出码 0。两轮合计 106 通过。
- 没有重跑全工作区测试或开展线上请求验证。`git diff --check` 通过；已有换行提示不影响退出码。
- [命令与结果](../.tmp/code-taste-refactor-20261201/validation.json)、[定向测试日志](../.tmp/code-taste-refactor-20261201/focused-tests.log)、[启动测试日志](../.tmp/code-taste-refactor-20261201/runtime-tests.log)、[调用方编译日志](../.tmp/code-taste-refactor-20261201/check-callers-final.log)。

行为边界变化：未知 EQ 类型不再默认为 IIR；提交非法设置直接拒绝；保存的 PCM 窗口偏好只按固定领域上限规范化，实际分配仍受播放器内存账本限制。旧配置类型/方法和持久化命名的快照/patch 别名已删除，调用方直接迁移。

## 判断与尺度

### 追加五项：已实施（T8–T12）

以下证据来自 T1–T7 完成后的源码。用户确认处理后，已按操作、状态和生命周期的真实归属直接迁移，未保留旧入口。证据列保留审查时定位，当前落点见最后一列。

| 项 | 重构前证据与维护成本 | 已实现的职责边界 |
| --- | --- | --- |
| T8 · 较高：音效请求混合两种生命周期 | `application/effects.rs:144` 的 `set_saturation` 在同一 patch 中，将 enabled/drive/mix 交给 coordinator 持久化，却直接把 threshold/input_gain/output_gain/highpass 写进 DSP 参数，最后返回 coordinator 快照。调用者必须另记哪些字段保存、哪些只影响运行时，以及快照覆盖了哪些修改。 | `TransientSaturationPatch` 只接收临时参数，返回实际 DSP 参数；持久化 enabled/drive/mix 只走设置协调器。删除混合写方法和 7 个重复 HTTP 音效写入口。 |
| T9 · 较高：跨平台公共协议依附于评论功能 | `catalog/service.rs:8`、`catalog/collection_service.rs:10`、`catalog/stream/qq.rs:6`、`catalog/stream/kugou.rs:8` 都依赖 `ncm::comments::providers`，实际使用 QQ/酷狗签名函数（`providers.rs:602`、646）。协议知识的归属随最初调用场景留下来了，维护者需要到“网易云评论”中寻找搜索、列表和播放的共同依赖。 | `application/providers/{qq,kugou}` 拥有平台签名及对应协议常量；评论、目录和流解析直接消费。合并重复的酷狗 Android 签名，将评论内部模块收为私有，无工厂或转发层。 |
| T10 · 较高：错误文案承担业务协议 | `analysis.rs:24`、28 用字符串包含 timed out/cancel 识别错误；`analysis/service.rs:189` 又按 Too many analysis jobs 前缀判 Busy；`webdav/browse.rs:71` 再写一份分类。上游先将 AppError 转 String，下游再猜回类别，改文案必须理解分支含义。 | 分析、扫描及最终提交贯穿 `AppError`；decoder 的取消按枚举转换。`AnalysisRuntime` 自己负责准入、超时与退出，接受工作闭包，不接收 AppState。删除全部文案分类辅助函数。 |
| T11 · 中：旧 EQ 兼容语义仍穿入核心 | `application/settings.rs:67` 并存 EqBands(map) 和 Equalizer(完整曲线与 preamp)；`audio_settings.rs:554` 为前者补零并偷偷读取当前 desired preamp，HTTP 预览仍调用它（`settings_handlers.rs:62`）。同一种预览有两套输入与缺省语义。 | HTTP 与桌面共用 tagged `PreviewPatch`，EQ 必须包含 10 段曲线与 preamp；删除 `EqBands` 预览变体和 `preview_eq_bands`，迁移 smoke 调用。旧格式直接拒绝。 |
| T12 · 中，上轮留存：AnalysisState 仍是杂物分组 | `application/state.rs:74` 同时存分析执行、扫描任务/调度、通用 background_jobs、缓存预算、启动计时和 WebDAV 指标；例如 IR 加载与队列入库也使用 analysis.background_jobs。名字没有表达真正的所有者。 | `TaskRegistry` 拥有任务恢复、编号、状态/令牌、持久化与保留；`LibraryScans` 拥有调度、容量、worker 限制及 close/drain；WebDAV 拥有默认来源/指标；IR 与播放列表导入归 playback.jobs；启动计时/缓存预算归应用 runtime。旧的散落操作直接迁移。 |

调用链现在明确为：HTTP/native 命令进入对应服务；持久化设置交协调器、临时音效交播放器、分析工作交执行器、扫描意图交扫描管理器。任务登记表统一负责持久化和恢复。超时后底层 worker 仍由执行器持有，实际退出才释放容量；取消等待不持任务表锁，原有提交屏障继续约束数据库写入。

本轮有意改变 HTTP 契约：完整 tagged preview 替代可选 volume/eq_bands 组合；`POST /domain/dsp/saturation/transient` 替代混合 saturation 写入。持久化音效只经 `/audio_settings/commit`。HTTP 路由清单同步为 137 个。没有兼容别名。未将长文件、UI builder 缩进或有独立并发语义的任务句柄直接判为坏设计。

#### T8–T12 定向验证

- 应用库、HTTP、GPUI 及测试目标编译通过（含 sumi-mcp 依赖），退出码 0。
- 应用相关测试 **66 通过、0 失败、0 忽略**：分析取消/超时/容量、扫描排队与关闭、任务恢复/保留/持久化失败、音效与 EQ 预览、平台签名与本地 HTTP 夹具、WebDAV/诊断、播放列表归属。
- HTTP 库目标测试 **3 通过、0 失败、0 忽略**：完整预览/临时音效语义、137 条路由的清单与注册及旧写路由拒绝。先前误选 binary 目标执行 0 项，不计入验证。
- 本轮合计 **69 项通过**，未重跑前轮完整集合、全工作区测试或对上游发送请求。格式化、限定文件差异检查通过。
- [实际命令与结果](../.tmp/code-taste-followup-20261201/validation.json)、[应用测试](../.tmp/code-taste-followup-20261201/focused-app-tests.log)、[HTTP 测试](../.tmp/code-taste-followup-20261201/focused-http-lib-tests.log)、[调用方编译](../.tmp/code-taste-followup-20261201/check-callers-final.log)。

### 追加七项：已实施（T13–T19）

本轮按歌曲事实、供应商协议、桌面投影/分页、缓存清理和下载复用的职责直接迁移。重构前基线保存于 `.tmp/code-taste-third-20261201/baseline/`；未用 Git HEAD 覆盖或重做已有修改。

| 项 | 重构前维护成本 | 已实现的职责边界 |
| --- | --- | --- |
| T13 · 网易云歌曲事实多份解释 | browse、summary、detail 各自解释艺人、专辑、封面、时长与音质；空 hr/sq 对象在不同入口产生不同档位。 | [ncm/song.rs](../crates/sumi-application/src/application/ncm/song.rs) 统一别名、有效字段和质量证据；三个入口保留各自投影要求，详情允许缺 ID/title，集合独立解析。 |
| T14 · 酷狗质量规则散落 | 搜索、歌单、资源详情分别验证 hash、汇集播放候选并推导展示质量。 | [kugou_variants.rs](../crates/sumi-application/src/application/catalog/kugou_variants.rs) 统一规则；wire adapter 只提取每档质量/hash/size。有效 hash 可作播放候选，展示档位另需正文件大小。 |
| T15 · 请求协议依附搜索/详情服务 | 多套 defaults、标准头、编码、发送和包装解析；播放反向依赖搜索服务。 | [gateway.rs](../crates/sumi-application/src/application/providers/kugou/gateway.rs) 统一请求身份/时间、标准头、正文签名与有界响应解析；搜索、集合、播放、评论只传端点业务参数并解释结果。旧 helper 删除。 |
| T16 · 桌面同一曲目投影复制两份 | 搜索与详情分别维护 `catalog_track_entry` 和 NCM 关系 ID 提取。 | [重构前 track_projection.rs](../.tmp/code-taste-fifth-20261201/baseline/apps/desktop-gpui/src/track_projection.rs) 拥有唯一纯投影，两个入口直接使用。 |
| T17 · 分页协议散在视图中 | Detail、load_more、apply_page 必须共同记住 missing/offset/more/query/continuation 的合法组合。 | [online/data.rs](../apps/desktop-gpui/src/online/data.rs) 的 Pager 表达未加载、完成、有效下一请求；`next_request`/`accept_page` 拥有协议转换，视图保留异步生命周期、代际屏障、选择和渲染。 |
| T18 · 统计对象兼任删除与播放器锁协议 | scan 用开关混合统计/清理，遍历直接知道播放器锁和路径槽位。 | [cache.rs](../crates/sumi-application/src/application/cache.rs) 的服务拥有暂停/清理，DTO 只作快照，测量只读；播放器 `with_unused_source` 在既有锁序下保护当前/预载来源。诊断服务与旧 cache_usage 模块不再持有清理入口。 |
| T19 · SQL 查询混入文件验证和质量策略 | downloaded_file_for/files 查询还访问文件系统，completed history 又有绕过指纹的路径存在判断。 | [local_files.rs](../crates/sumi-application/src/application/downloads/local_files.rs) 统一验证和质量选择；[admission.rs](../crates/sumi-application/src/application/downloads/admission.rs) 验证批次与复用资格；数据库只读写具名存储事实并执行事务约束，历史 Skip 捷径删除。 |

有意统一或改变的行为：

- 网易云摘要的 `SQ` 标签统一成 `Lossless`；空质量对象不再产生档位，browse 支持完整已知档位，歌曲字段回退按有效值选择。
- 酷狗 FileHash-only 响应现在也显式生成 128 档播放 metadata；评论和曲库共用匿名客户端身份。艺术家请求正文 key、签名 query 使用同一次时间捕获；Unix epoch 前时钟显式报错。无正文签空字节，JSON 编码一次后用于签名和发送；删除没有实际调用者的 sign-null/send-empty 分支。
- 缓存清理结束后在写入仍暂停时重新统计剩余字节。保留只处理直属普通文件、不递归、跳过链接、保护正在播放与预载来源的边界。
- 文件缺失/被替换视为不可复用；不可读取和损坏指纹记录显式报错。历史 Skip 不等于歌曲已经下载，新请求由发布阶段按当前目标处理冲突；不会把外部文件登记为可复用来源。

#### T13–T19 定向验证

- 应用相关测试 **79 通过、0 失败、1 忽略**：歌曲字段/质量投影、酷狗请求签名字节与响应解析、collection continuation、缓存清理保护、下载复用/归属/发布/事务。忽略项是既有 `SUMI_DOWNLOAD_FORMATS` 专用素材测试。
- 桌面相关测试 **8 通过、0 失败、0 忽略**：共享曲目投影、集合路由、NCM ID 批次消耗、原始 offset 推进和订阅代际保护。本轮合计 **87 项通过**。
- 最终 HTTP/GPUI 及测试目标编译通过，包含桌面 `native-probe` 分支和 sumi-mcp 依赖，退出码 0。中途一次 SQL 查询编辑错误导致桌面检查失败，已修正并由应用测试和最终调用方编译验证；失败日志保留。
- 所有协议测试仅用本地夹具，没有发送上游请求；没有运行全库测试、真实音频设备测试或视觉 UI 验收。未创建独立构建目录，Cargo 缓存与测试临时文件仍由仓库脚本约束在仓库内。
- 本轮增量已对照修改前 baseline 复核，限定格式检查及 `git diff --check` 均通过。旧重复实现和兼容转发删除，未提交 Git。
- [实际命令与结果](../.tmp/code-taste-third-20261201/validation.json)、[应用测试](../.tmp/code-taste-third-20261201/app-tests.log)、[桌面测试](../.tmp/code-taste-third-20261201/desktop-tests.log)、[最终调用方编译](../.tmp/code-taste-third-20261201/callers-final-check.log)、[本轮增量](../.tmp/code-taste-third-20261201/incremental.diff)。

### 继续审查与实施：T20–T25

以下证据保留上一轮审查时的源码定位。用户确认重构后，本轮已按来源模型、业务生命周期、供应商协议与上传状态的真实职责迁移，旧入口和重复实现删除。基线保存于 `.tmp/code-taste-fourth-20261201/baseline/`；已有未提交工作未被覆盖。

#### T20 · 较高：队列输入有类型，读取后却退回字符串和空值约定

**证据**：[app_database/types.rs](../crates/sumi-application/src/app_database/types.rs) 的 `QueueEntryRecord`（628）同时暴露 `source_identity: String`、`source_key: Option<String>`、`source_path: String`、可选 `track_id` 和 `provider_metadata_json`。同文件的输入 `QueueEntryInput`（652）与 `QueueSourceSelection`（662）已有明确变体，读取侧却没有保留来源语义。

[source_access.rs](../crates/sumi-application/src/application/playback/source_access.rs)（65）重新解释 `public/webdav/infer`，并自行检查 WebDAV key；[load.rs](../crates/sumi-application/src/application/playback/load.rs)（81）与 [queue_preload.rs](../crates/sumi-application/src/application/playback/queue_preload.rs)（132）用“空路径且有 track_id”识别待解析来源，[application/queue.rs](../crates/sumi-application/src/application/queue.rs)（445、528）则检查空路径。[重构前 ncm/queue.rs](../.tmp/code-taste-fourth-20261201/baseline/crates/sumi-app/src/application/ncm/queue.rs)（216）与 [queue_source.rs](../crates/sumi-application/src/application/playback/queue_source.rs)（57）各自解码 provider metadata。

**维护成本**：存储编码成为多个业务调用方必须掌握的知识。增加来源或调整合法字段组合，需要同时理解播放、预载、下一首和刷新；仅看结构体无法知道哪些组合有效。本项与 T6 已完成的队列状态枚举、准备身份类型化不同。

**建议边界**：在存储读取边界一次解码为明确的待解析/可播放来源及访问身份；上层使用具名状态和已解析的供应商元数据。保留队列条目身份、在线曲目身份、凭据归属及代际约束，无需跨业务状态框架。

#### T21 · 较高：QQ 请求协议仍有三处实现，签名开关还暗含客户端身份

**证据**：[catalog/service.rs](../crates/sumi-application/src/application/catalog/service.rs)（286、318、338）自行组装 Lite `comm`、编码、签名、设置请求头、发送并解释业务响应；[collection_service.rs](../crates/sumi-application/src/application/catalog/collection_service.rs) 的 `send_qq_fcg`（294）和 `qq_fcg_request`（331）重复这些协议知识，还引用搜索服务的 `QQ_SEARCH_ENDPOINT`（300）。[重构前 comments/providers.rs](../.tmp/code-taste-fifth-20261201/baseline/crates/sumi-app/src/application/ncm/comments/providers.rs)（140）另有 Lite 搜索及 search-id 构造。

评论模块的 `qq_request_at(..., signed: bool)`（202）不仅决定签名（234），还决定 `cv/v` 与 `tmeAppID`（212–217）。调用方传一个布尔值，实际选择的是一组客户端协议。

**维护成本**：修改同一种 QQ 客户端身份、公共头或响应包装规则，需要找齐搜索、集合、评论三处；布尔参数隐藏了选择协议的含义。T9 只统一了签名函数，T15 处理酷狗，本项仍未消除。

**建议边界**：QQ provider 明确拥有 Lite 请求、原生评论请求及各自响应包装；业务适配器传业务参数、解释业务结果，共享 Lite 搜索构造。保留 [stream/qq.rs](../crates/sumi-application/src/application/catalog/stream/qq.rs) 中签名详情 `req_0`、无签名 Web vkey，以及歌单 GET/JSONP 的真实协议差异，不用万能 profile 或一组布尔开关压平它们。

#### T22 · 较高：跨平台在线队列仍由网易云账号请求流程拥有

**证据**：[online_playback.rs](../apps/desktop-gpui/src/online_playback.rs)（22–36）识别全为 QQ/酷狗的列表后，仍调用 `ncm().queue_tracks(None, 0, ...)`。[重构前 ncm/queue.rs](../.tmp/code-taste-fourth-20261201/baseline/crates/sumi-app/src/application/ncm/queue.rs)（22）无条件进入 `perform_with_intent`；`queue_requires_account`（26）只跳过局部用户和 revision 检查，通用队列修改仍经 NCM `RequestContext::commit`（48）。

[ncm.rs](../crates/sumi-application/src/application/ncm.rs) 的准入阶段（612–624）读取 NCM 账号并捕获 SDK、cookie 与 revision，提交阶段（184）和最终完成阶段（598）无条件比较 NCM revision。与此同时，`resolve_queue_track` 已按 provider 区分 NCM 与 QQ/酷狗解析（`ncm/queue.rs:207`）。

**维护成本**：这不是目录命名问题；跨平台队列真实依赖网易云账号生命周期。新增平台或调整队列提交、取消规则，都要先理解网易云请求执行语义。现有 `anonymous_provider_queue_does_not_bind_to_the_ncm_account` 测的是局部 helper，不能据此证明外层流程没有账号依赖；本轮未据此宣称已复现切号故障。

**建议边界**：队列域拥有平台无关输入、播放意图、持久化及发布；供应商解析器负责获取流，仅网易云分支捕获并校验网易云账号。保留关闭、取消、播放代际与提交屏障，直接迁移调用方，不保留 NCM 队列转发入口。

#### T23 · 较高：公共 Shazam 识曲依附网易云服务生命周期

**证据**：[重构前 ncm/recognition.rs](../.tmp/code-taste-fourth-20261201/baseline/crates/sumi-app/src/application/ncm/recognition.rs) 的 `recognize`（143）通过 `NcmService::perform_cancellable`（150）执行指纹生成、Shazam 请求和可选 NCM 映射。`recognize_signature`（183）先取得 Shazam 结果，再尝试网易云映射；映射失败仍可返回识别信息（199–205）。整个识别请求却同时接受 [ncm.rs](../crates/sumi-application/src/application/ncm.rs) 的账号快照、统一 12 秒期限（577）及最终 NCM revision 校验（598）。

**维护成本**：识曲主流程和可选平台映射没有独立归属。调整指纹阶段、Shazam 超时或识曲取消，需要进入网易云请求基础设施；增加其他映射目标也会继续扩大 NCM 服务职责。采集入口虽然同样挂在 `NcmService`，采集本身没有进入该账号请求流程，不能把两者混为一谈。

**建议边界**：识曲服务拥有采集、指纹与识别生命周期；Shazam 实现拥有其请求协议，网易云仅提供识别后的可选映射。保留取消、阶段通知与桌面 generation/focus 约束，无需引入插件框架。

#### T24 · 中：上传状态依靠多个字段组合和散落赋值维持

**证据**：[cloud_upload.rs](../crates/sumi-application/src/application/cloud_upload.rs) 的 `Row`（49）并列保存 `stage`、`error` 与 `retryable`。账号切换（130）同时改失败阶段、错误与重试资格；重试入口（307）重置这些字段；领取任务（365）切阶段；完成处理（402）再次组织成功、失败、取消及重试资格。[桌面 cloud/upload.rs](../apps/desktop-gpui/src/cloud/upload.rs) 的 `row_action`（507）又按阶段与 retryable 解释可呈现操作。

**维护成本**：合法状态没有直接表达在模型里。新增终态或调整重试规则时，要逐个核对各入口的赋值是否完整，阅读一个字段不能确定其含义。UI 主按钮选择与后台允许操作不必一一相同，本项不把这种差异直接当作 bug。

**建议边界**：上传域使用携带失败信息和重试资格的状态枚举，通过具名转移与能力方法维护规则；UI 保留图标、文案及主按钮选择。账号切换使排队行失败、活动行继续使用捕获账号是 [现有契约](../.trellis/spec/backend/remote-fetch-boundaries.md)（200–204），应保留。

#### T25 · 中：上传传输协议直接掌握队列通知与节流规则

**证据**：[cloud_upload.rs](../crates/sumi-application/src/application/cloud_upload.rs) 的 `Active`（100）包含取消、已发送字节、watch sender 和进度节流时间。[cloud_upload/protocol.rs](../crates/sumi-application/src/application/cloud_upload/protocol.rs) 的 `send_file`（494）拆出字段传给 `file_stream`（538）；后者在读取字节与校验 MD5 的同时，直接累加 atomic、锁住节流状态、执行 200ms 通知规则并递增 watch revision（595–604）。

**维护成本**：传输模块知道了队列如何通知订阅者。更换进度通知方式或调整节流策略，必须进入文件读取循环；`Active` 虽已分组，行为知识仍散在对象外。这与 T24 的行状态转换是两个独立职责。

**建议边界**：上传域拥有一个窄的进度句柄，封装记录字节、读取累计量与通知节流；协议负责取消、传输、完整性校验及停滞检测。无需跨上传/下载的通用进度框架。

#### T20–T25 实施落点

| 项 | 已实现的职责边界 |
| --- | --- |
| T20 | `QueueEntrySource` 表达待解析在线身份或明确路径/访问方式；SQL 解码独自解释空路径、来源字符串与 JSON。`MissingWebDav` 保留失效来源而禁止凭据回退；共享 `track_metadata` 数据类型不依赖应用层。播放、预载、歌词、快照、桌面和 HTTP 直接消费新模型。 |
| T21 | `providers/qq.rs` 拥有 Lite 请求/搜索、原生评论身份、签名字节和业务响应包装。删除三处重复构造、search-id 与 signed 开关；保留 req_0、Web vkey 和 GET/JSONP 的真实区别。 |
| T22 | `QueueService::queue_tracks` 接受平台无关 `QueueTrack`，拥有准入、意图、持久化和发布。仅 NCM 分支捕获 `QueueSession`。懒准备复用调用者监督任务，不重复占用 playback.jobs；关闭和同一期限约束准入/解析，停止等待时取消 catalog 请求。旧 NCM queue 模块删除。 |
| T23 | `RecognitionService` 与独立、容量为 4 的任务组拥有采集、指纹、Shazam 识别和关闭；NCM 只提供可选映射。通用有界 HTTP 解码迁至 providers；UI 直接迁移服务入口。 |
| T24 | `UploadState::Failed { message, retryable }` 将关联信息放入状态；账号失效、领取、排队取消、重试、阶段推进和完成有明确操作。桌面保留展示与主按钮选择。 |
| T25 | `Progress` 拥有字节计数与 watch/200ms 节流；传输仅接收取消令牌、进度句柄并上报有限步骤。读取、长度/MD5 和停滞检查仍归协议。 |

有意调整的契约：

- 队列读出与 HTTP/native probe 使用 tagged `source`，删除旧扁平来源字段和 metadata JSON；没有兼容字段或转发。存储格式继续由数据库边界解释，损坏 JSON、平台不匹配或缺曲目身份的待解析行明确报错。
- QQ Lite 搜索/集合不再将缺失业务码默认视为成功，也不接受顶层 data 回退；Lite 搜索统一匿名 cookie。原生评论仍无签名、无 cookie。
- Shazam 成功结果不再被 NCM 切号或可选映射失败抹掉；识别保留 12 秒期限，映射只使用剩余时间，取消/关闭仍终止操作。
- 本轮没有修改 UI 布局或性能算法；不作性能提升声明。账号隔离、队列 occurrence、代际和提交屏障继续存在。

#### T20–T25 定向验证

- 应用定向测试 **103 通过、0 失败、0 忽略**：队列/账号提交屏障、来源解码/刷新、WebDAV 凭据归属、播放投影、QQ 本地请求夹具、识曲取消/映射、上传状态/传输/进度。首组 100 项通过后，纯元数据类型迁至共享模块；后续补验 3 项账号/重复 URL/刷新边界通过，未重跑无逻辑变化的完整集合。
- 桌面定向测试 **10 通过、0 失败、0 忽略**：队列投影、订阅代际和上传行操作；合计 **113 项通过**。
- 应用、HTTP、GPUI 含测试及 native-probe 目标编译已通过；共享模型迁移后的最终调用方检查结果见日志。中途编译发现旧队列字段/导入残留，已直接迁移；失败日志保留。
- 定向格式检查、限定差异检查和新文件空白检查通过；没有全库测试、上游请求、真实设备或视觉验收。未创建独立构建目录，缓存/临时产物保留在仓库包装脚本指定位置。未提交 Git。
- [命令与结果](../.tmp/code-taste-fourth-20261201/validation.json)、[应用测试](../.tmp/code-taste-fourth-20261201/app-tests.log)、[队列边界补验](../.tmp/code-taste-fourth-20261201/queue-boundary-tests.log)、[桌面测试](../.tmp/code-taste-fourth-20261201/desktop-tests.log)、[最终调用方编译](../.tmp/code-taste-fourth-20261201/callers-final-check-after-model-move.log)、[本轮增量](../.tmp/code-taste-fourth-20261201/incremental.diff)。


本次确认的品味债集中在：**配置职责堆积、规则知识多处抄写、小行为依赖过宽、业务状态依赖位置记忆，以及流程缺少共同的完成边界。** T1–T25 已记录对应处置；评价标准仍是职责和理解成本。

- **值得重构**：能指出重复的业务知识或不合理的职责归属；调整后减少必须同时理解、修改的位置。
- **直接整理**：局部类型、命名或布局不足，不必增加服务、trait、策略类或通用框架。
- **保留结构**：复杂度承担具体的实时性、异步完成、资源或展示职责；未找到成本更低且保持语义的替代。

文件长、字段多、层数多是线索。需要继续回答：它们是否一起变化，每层是否有自己的职责，抽象是否把复杂度隐藏后转嫁给调用者。

## 重点发现

### T1 · 值得重构：config.rs 成了职责杂物模块

**位置**：[config.rs](../crates/sumi-application/src/config.rs) 的 `ProcessEnvironment`（104）、`EngineSettings`（355）、`RuntimeServerConfig`（391）、`SettingField`（787）、`atomic_write_settings`（983）、Windows `replace_settings_file`（1057）。

同一文件包含音频设置模型与默认值、进程环境读取、HTTP 服务参数、局部更新、字段身份、原子写文件、Windows API。修改 Windows 持久化策略、增加 HTTP 参数、修改音频设置都会进入这个模块，但它们并没有共同的变化原因。

坏味道是低内聚、名字过宽，不是“1,557 行必然有错”。设置模型和约束应归音频设置域，环境装配归启动边界，原子写文件归持久化，服务参数归可选服务的配置边界。直接迁移调用方，不加 ConfigService → ConfigManager → ConfigRepository 包装链。

### T2 · 值得重构：同一设置规则在三个阶段重新手写

**位置**：[config.rs](../crates/sumi-application/src/config.rs) 的 `normalized()`（641）、`apply_update()`（686）；[audio_settings.rs](../crates/sumi-application/src/audio_settings.rs) 的 `validate_update()`（669）。

`dynamic_loudness.strength` 的 0..1 在 config 的 664、765 行和 audio_settings 的 774–779 行分别出现；saturation drive 的 0..2、preamp 的 -6..0 也重复。noise-shaper 的合法拼写集合同时出现在解析与提交验证中。

即使它们现在一致，修改规则仍需全局找齐副本。加载时裁剪、用户提交时拒绝可以是不同策略，但不必各自抄写允许范围与合法值。

应共享域内范围和类型解析，保留不同入口的处理策略；不必发明反射框架或设置 DSL。

另有字段搬运成本：[settings.rs](../crates/sumi-application/src/settings.rs) 的扁平 `PersistentSettings` 与两个转换（21、54、88），[state_view.rs](../crates/sumi-application/src/application/state_view.rs) 的 Raw/对外快照，以及 patch、字段枚举、运行时应用各自维护字段清单。它们有部分真实语义差异，不能全部合成一个结构。先收拢规则，再按共同语义减少逐字段搬运，不为删 DTO 丢掉持久化子集、未指定、desired/effective 等边界。

### T3 · 值得收窄：小行为也拿整个 AppState

**位置**：[phase_timing.rs](../crates/sumi-application/src/application/diagnostics/phase_timing.rs) 的 `build_playback_phase_diagnostics(data: &AppState)`（107）。第一步取 `data.player_shared`，后续约 367 行读取播放计时、计算并映射结果。

参数没有表达真实依赖，反而让函数看起来依赖整个应用。[diagnostics.rs](../crates/sumi-application/src/application/diagnostics.rs) 的整体测试经通用夹具创建数据库、分析 runtime、AudioPlayer；这适合接线验证，但纯计时投影可以更容易独立理解和测试。

应将采集与纯计算分开，接收实际需要的只读输入。无需依赖注入容器，也不应把机械映射拆成几十个三行函数。

同类问题原见 [application/state.rs](../crates/sumi-application/src/application/state.rs) 的 `AnalysisState`：分析、扫描、缓存预算、启动耗时和 WebDAV 指标混放。本次 T12 已按操作所有者调整；字段分组本身不足以建立职责边界。

### T4 · 值得重构：字段分组了，转换知识还在对象外

**位置**：[SharedState](../crates/sumi-application/src/player/state.rs)（700）；[application/playback/load.rs](../crates/sumi-application/src/application/playback/load.rs) 的 gapless 发布（392–403）；[queue_order.rs](../crates/sumi-application/src/application/playback/queue_order.rs) 的快照持久化（8）。

应用层手动取 pending path、metadata、loudness，再逐项写 current metadata、file_path、current_track_path 和 queue entry。维护者必须知道播放器字段布局、关联关系及提交顺序。新增一个随切歌提交的字段，需要找齐外部流程。

已有 generation 和 publication guard，并不意味着这种跨模块知识合理；本项也不据此断言存在竞态。应由状态所有者提供明确的曲目身份/元数据提交操作，应用层负责数据库与业务效果。不能为了统一，把 SQL、文件 I/O 塞回播放器或 callback。

### T5 · 值得重构：下载有四套收尾步骤，没有一个完成语义

**位置**：[worker.rs](../crates/sumi-application/src/application/downloads/worker.rs) 的恢复分支（225）、正常完成（403）、`recover_publications()`（439）；[downloads/mod.rs](../crates/sumi-application/src/application/downloads/mod.rs) 的 `action()` 恢复（185）。

四处各自组合接收文件、登记所有权、合并提示、登记来源、完成任务。读者需要比较入口才能理解“完成”意味着什么；新增完成后的行为，也必须记住全部入口。上一轮只强调吞异常，漏掉了真正值得重构的原因。

应统一语义具体的发布收尾操作，各入口保留编排。即使没有任何已知 bug，这项也值得做。不要提取十几个参数、靠多个 bool 改变语义的万能 finish 函数。

### T6 · 直接整理：用位置元组和字符串承载业务类别

**位置**：[application/state.rs](../crates/sumi-application/src/application/state.rs) 的 `Mutex<Option<(i64, u64, u64)>>`（127）；[queue_source.rs](../crates/sumi-application/src/application/playback/queue_source.rs) 的 `QueuePreparationLease.key`（244）和 `let key = (entry.entry_id, intent, generation)`（263）。

两个 u64 分别代表意图和加载代际，类型没有字段名，key 也没有说明含义。必须跳到构造点才能解释位置。这是具体的命名、建模不足，无需证明有人已经传反。

队列 `status: &str`、`download_url_expired:` 错误前缀也把领域类别藏在字符串约定里。给元组一个带字段名的小结构，给稳定状态/结果使用域内枚举即可；无需包装所有整数，也不建跨业务状态大全。

### T7 · 直接整理：控制流压成单行，读者要先手工排版

**位置**：[downloads/transfer.rs](../crates/sumi-application/src/application/downloads/transfer.rs) 的 125、218 行：各把 select、取消、超时、flush、提前返回及错误转换压成约 291、318 字符的一行。

即使行为正确，也没有清楚表达执行阶段。展开宏分支、命名中间结果即可。长 UI builder 则应按行组件、交互策略或状态职责提取，不把每个 child 调用都包成函数。

## 有复杂度，但不继续机械拆分

| 对象 | 判断 |
| --- | --- |
| `LibraryView` 多文件、多路由 | T31 复核推翻此前保留判断：已有子模块并未给列表和文件夹状态建立独立所有权。现已按交互生命周期拆为实体，页面保留必要组合职责；不按路由复制选择逻辑。 |
| 设置搜索 `SearchMetadataMode` | T35 复核推翻此前保留判断：作用域恢复不能消除隐式构造模式的理解成本。具名 Setting 统一 UI 与搜索描述，页面无需为搜索重建；旧模式及惰性双用途构造入口已删除。 |
| OrderedJobs、Ticket、cancellation、generation | 各自承担提交顺序、结果、生命周期和旧结果隔离。不能只因链长就认定过度设计；删层前要说明谁接手职责。 |
| atomic 与两阶段发布 | 实时约束确实需要协议。应收紧写入边界，不能为了代码短让 callback 获取大 mutex。 |
| 大块诊断映射 | 机械重复有维护成本，但表达直接；优先级低于业务规则多份实现。 |
| UI 尺寸、DSP 数值 | 有清晰上下文时直接数值可能更易读。含义不明、单位不清或策略多处漂移时才值得抽取。 |
| 云空间观测与匹配提交 | 容量观测 token、匹配前后 revision 与单一 mutation owner 各有明确职责；不因状态多就删掉一致性屏障。 |
| 标签编辑的发布与索引事务 | 共用 writer lock 和索引重试有明确文件发布/数据库协调契约，不能把必要等待机械归为 sleep 掩盖竞态。 |

保留判断对照当前源码及 [已有结构审查处置](../.trellis/research/11-24-gpui-structural-audit/completion.md)，不是靠历史完成标签证明质量。

## 所列特征覆盖

| 特征 | 本次品味判断 |
| --- | --- |
| 高耦合、边界模糊 | T1/T3/T4、T22/T23/T25 已处理；T26/T27 移除无关账号依赖，T34/T37 将多业务 HTTP 与曲库视图规则归回明确所有者。 |
| 上帝类、巨型函数 | T1/T5 已处理；T31/T32/T33/T36/T38/T39 进一步按列表交互、流水线阶段、事件投影及资源生命周期拆分所有权，不按总行数定罪。 |
| 复制粘贴 | T2 是知识重复，T5 是业务流程重复；本轮 T21 确认 QQ 协议三处维护并统一归属，优先于外观相似的 UI。 |
| 无设计/过度设计 | 局部边界不足；暂未确认七八层 CRUD 框架式问题，保留实际异步职责。 |
| 命名灾难 | T6 的 key/attempt 与位置元组是局部例子；cx、循环索引不是无意义命名。 |
| 死亡嵌套 | UI 树缩进不等于业务判断层数；T7 应整理。未声称穷尽全库嵌套问题。 |
| 魔法数字/硬编码 | T2 规则范围多份、T6 状态字符串；不是把每个数值改成常量。 |
| 注释陷阱 | 播放状态仍称 WS pusher 消费事件，实际是应用事件桥；所有权注释已过时。未确认普遍零注释和僵尸注释。 |
| 全局可变状态 | T4 共享可写面偏宽；没有 static mut 不能反证状态设计好。 |
| 隐式副作用 | T35 已移除设置搜索的隐式模式切换；搜索不再借构造隐藏控件获取描述。未确认典型 getter 偷写业务数据。 |
| 万能结构/超长参数 | T3/T6/T20 已处理；本轮 T29 已分开曲目/合集并删除网易云混合模型的往返投影。 |
| 类型/空值混乱 | T6/T20/T24 已处理；本轮 T28 已明确音质语义，T30 已集中下载状态转移。 |
| 吞异常 | 原附录有实例；品味问题是错误信息被擦掉、完成语义不清，加日志不能代替建模。 |
| 面向巧合编程 | 暂未确认固定 sleep 代替完成条件的典型生产代码；有 ready/failed/deadline 的等待有明确语义。 |
| 补丁摞补丁 | T5 多套收尾和 T6 字符串信号值得收拢；保护条件先理解用途再删。 |
| 幽灵逻辑 | 旧架构注释已确认；未找到足够证据宣称大量退役业务仍参与计算。 |
| 零测试/不可测试 | T3 体现“有测试”和“容易隔离依赖”是两回事；不用数量为设计辩护。 |
| 依赖地狱 | 多版本与本地 patch 有成本；构建成功不证明依赖节制、易升级。本轮未完成逐依赖必要性审查。 |
| 版本控制混乱 | 标题总体可追溯，部分提交较大；按能否独立理解、验证和回滚评价，不按文件数一票否决。 |
| 文档缺失/脱节 | 文档存在但有旧架构说明、失效入口；部分 spec 超千行，寻找当前规则也有成本。 |

## 顺序与边界

T1–T39 均已实施，当前职责落点和验证边界见各轮实施栏。重构围绕变化原因、状态语义与依赖方向，不按文件长度拆分。

前轮扫描用于定位候选，本轮重点追读上述模块，不冒充对 21 万行逐行完成品味验收。历史测试仅作为功能背景：1,239 通过、16 忽略。T1–T25 的定向验证结果见对应章节；T26–T30 的编译、应用与桌面定向验证见前轮实施栏；T31–T39 见当前实施栏。测试结果不用于给设计打分。
