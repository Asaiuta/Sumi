# 代码品味与维护成本审查

## 串行锁、出站策略与维护边界收敛（2026-12-03）

复核第 4 类问题后按实际所有权处理。`source_policy.rs` 本身没有创建 HTTP client；曲库纯读已在 `db_jobs`，账号快照则仍需与账号 revision 的变更顺序一致，未机械迁出控制队列。

- AppDatabase 改为一个 WAL writer 与一个独立只读连接。57 个读取入口使用 `read_snapshot`，多条 SQL 在同一快照中完成；读取不再等待 writer 的 Rust mutex，读请求之间仍串行。`MEDIA_PATH` 在两条连接注册；普通内存单测保留单连接，真实并发回归使用磁盘 WAL。
- 扫描批次及 CUE 文件版本校验移到 SQLite 锁外。扫描与标签替换共用独立 `media_publication`，锁顺序固定为该 gate → writer。保留 CUE 单 sheet 原子提交及取消提交门控。标签编辑最终授权、替换和索引仍在短 writer 段内，避免失去“文件已保存、索引失败”的保护；没有用可能不递增的 catalog revision 冒充文件版本。
- 匿名 QQ/Kugou 搜索和合集完成不再提交无状态 control 闭包；在线任务直接返回，统一在请求等待和返回前复核 shutdown、cancel、deadline。回归实际占住 control 队列后完成匿名搜索。
- `http_policy` 统一公共地址分类、URL literal 检查、DNS resolver 与 async/blocking builder；公共 provider 请求共用限时客户端和逐跳公共地址检查，改为直连以避免代理绕过本地 DNS 策略。音频缓存与下载共享 CDN allowlist/redirect 规则，缓存保留 12 秒 deadline，并将 NCM 的 HTTP CDN 地址升级为 HTTPS 后校验。上传仍保留按用途的域名与无重定向规则；允许系统代理的 CDN/上传分支明确不声称能验证代理端 DNS。WebDAV PROPFIND 保留配置私网 NAS、同源凭据重定向与独立超时；core 解码器原有私网限制未被这次修改解除。
- NCM、播放器与数据库共用 HTTP URL 分类；WebDAV 浏览路径直接拒绝绝对 URL。合集与酷狗资源页共用相同的 HTML 文本提取；普通文本、数值类型和数字字符串容错有语义差异，保留相应 parser。
- 应用诊断统一英文源消息，使用已有 UI 中英翻译边界；保留旧持久化任务消息所需的翻译键。供应商分类、上游文本与曲目元数据不作翻译迁移。
- `application::maintenance::PortableSettings` 拥有音频字段白名单、audio/online 校验及恢复；后端拥有 SQLite sidecar、设置与缓存清理。UI 只处理自己的设置、搜索/窗口状态、pending intent 与缓存位置标记。v2 备份、机器字段保留及部分失败重试保持。复制文件前的 metadata 检查移到后台，最新复制任务持有完成权，Win32 剪贴板操作仍在 UI 线程。

验证：后端主集合 **282 passed / 0 failed / 3 ignored**，后续 URL 调用方回归 **36 passed**（34 项重叠，后端去重 **284** 项）；桌面备份、维护、菜单、双语 **22 passed**，同一测试产物单独执行真实服务重启/清理 **1 passed**，桌面合计 **23** 项。三个跳过项为 10 万曲库基准、需要生成音频夹具的下载容器测试、需真实音频设备的标签编辑播放恢复。WAL 快照与并发写、扫描校验期间独立数据库操作、标签保存后索引失败、取消/到期完成、私网 DNS 和禁止重定向第二跳均有离线回归。首次回归暴露一处漏迁的账号失效诊断写入点，修正后通过。

最终 native-probe 桌面及测试代码 `cargo check` exit 0、无 warning；74 个限定 Rust 文件格式检查与 diff 检查通过。只读源码注释在最后类型检查后纠正，未改变行为。构建期间保留其他会话的工作，复用仓库共享 target/Cargo home/temp；等待共享构建锁不解释为首次构建。未重建 release，未再次遍历整套 GUI，也没有向真实上游账号发送测试流量，不能据此宣称所有线上功能已验收。详见 [验收记录](../.tmp/serialization-20261203/validation.json) 与 [本轮增量差异](../.tmp/serialization-20261203/owned.diff)。

## 探针隔离与规范收敛（2026-12-03）

按本轮开始时的工作区重新核对，问题成立，但原数字已过期：spec 是 7,381 行；三份目标文档为 database 655、quality 1,112、GPUI 1,239 行。统计全部原生 `.rs`，探针专用文件（native_probe、render_probe、probe.rs）7 个、1,738 行；其余文件中，匹配 feature、探针宏、探针调用和 probe_* 名称的去重行是 129 行／39 文件，包含 22 个测试专用 probe_* 函数。真实产品热键冲突探测 probe_hotkey 不计入测试后门。此口径与原审计的“96 处”不同，不将差异解释为代码回归。

- 删除全局 probe_content! 和生产视图的测试方法；观察与夹具注入改为 feature-gated 子模块中的函数。利用 Rust 子模块私有访问，不扩大字段权限，不增加生产转发方法。共享夹具归 native_probe/fixtures；真实操作仍调用现有业务入口，Inspect 直接读实际实体且不创建页面。
- Client/Desktop 不再保存探针收件箱或接收任务；启动就绪值交接收件箱，探针自身持有 UI 驱动。工作线程仍使用原有可 join 的所有者。渲染/实例计数集中于观测模块，普通构建为空操作；启动、动作分派与 gated 模块声明仍是必要接入点。
- 原生托盘根据当前桌面的真实 shell 可用性注册；无 shell 时等待 TaskbarCreated。删除安装阶段 CODEX_ACCEPTANCE_DESKTOP 特判。运行库暂存器同时删除无人消费的 sidecar-runtime 复制目的地，保留可执行文件旁和 deps 的依赖闭包暂存。
- 三份 spec 改为按职责组织的当前契约，删除重复签名、七段模板和补丁编年史；保留原用户确认的日期、条件和历史证据链接。修订现有索引和探针文档，不把删掉的全文复制成新的规范巨石。
- 采集来源清单自动包含全部原生 Rust 源码及嵌套适配器。边界回归在修改前快照上检出 24 处违规；当前 Python 54 项通过。原有场景断言仍预期设置 About=13，实际现有模型/场景早已为 11；同步断言到现有 12 类，未改变设置模型或场景。

当前三份规范为 **226／307／447 行**，合计 **3,006 → 980 行**；database 的 7 行净增来自并行会话的新读写连接契约，已保留。按相同扫描口径，生产模块探针匹配行 **129 → 57**、文件 **39 → 36**、测试专用函数 **22 → 0**；剩余主要是编译声明、启动分派和观测记录。探针专用文件由 7 增到 25：这是私有状态所有者下的编译隔离，不能称为探针总量消失。

验证：桌面 native-probe 测试 **269 passed / 0 failed / 7 ignored**；Python **54 passed**；Windows runtime staging **6 passed**；普通构建 all-targets 和探针 all-targets 检查通过，Ruff/compileall、限定 rustfmt、diff 空白和文档链接检查通过。当时严格 Clippy 检出 **12 项原有 lint**（exit 101），逐项位置与本轮开始快照核对，见 [对照](../.tmp/probe-spec-refactor-20261203/clippy-baseline-comparison.json)；探针隔离引入的两处冗余闭包已在该轮修正。

后续按用户要求修复上述 **12 项 lint**：`Tracks` 的专辑标记直接从 `TrackScope.route` 推导，删除重复字段和参数；其余清理 Copy 值的 clone、嵌套条件、固定像素分块和无效默认更新，三个测试模块移至文件末尾。未增加参数包装、兼容层或 lint 豁免。桌面与 Windows runtime staging 的普通／native-probe 两种组合严格 Clippy（`--all-targets --no-deps -- -D warnings`）均 **exit 0**；桌面 native-probe 测试再次 **269 passed / 0 failed / 7 ignored**，限定格式与差异空白检查通过。本次修改的 11 个 Rust 文件在验证期间未变；命令结果、源码哈希和增量差异见 [验证记录](../.tmp/clippy-fixes-20261203/validation.json)。此结论仅覆盖这两个 package 的检查范围。

无 shell 的非活动桌面上，实际探针 **16 组**功能检查通过，覆盖惰性页面 Inspect、6 类内容状态、搜索夹具/滚动/分页、cloud/liked/online 行夹具、账号、播放器/工具箱、桌面歌词、菜单/反馈及 12 类设置/越界输入。应用正常 **exit 0**，无强杀/残余子进程、无前台或输入桌面切换。二进制 SHA-256 `e5c13e5a5c287806102ac58d982851004fbcc89ff290a2229c451a13ec8ac5d3`。首次冒烟因脚本在未加载曲目时要求全屏而失败；补上真实本地静音文件后第二次通过，原失败和清理日志保留。运行后仅将两处闭包改为同一函数指针，最终编译另验。共享工作区两次中间编译撞上其他会话的未完成语法/格式写入，其失败日志也保留。

隔离桌面上的任务栏/光标 API 错误以及退出时音频命令通道告警仍在日志中；这次不声称系统托盘像素、物理输入、真实设备音质或性能预算已验收。自动安全审查以 `blocked by policy` 拒绝递归及逐文件清理已核实归属的验收副本，约 **112 MB** 暂留 `.tmp/probe-spec-refactor-20261203/native-bin`；未删除共享 target。

历史性能数字从规范中移出，仅保留其原限定：旧 debug/in-memory 100k 行查询的 warm p50 为普通页 369 ms、筛选 1,000 行 3.59 s、歌手分组 3.68 s、完整快照 3.64 s，cold 首页 1.11 s；完整快照只是无竞争上界代理，并非锁持有测量。旧 SQLite 3.50.4 隔离 CTE 比较在 2k／4k／8k 行为 145.5/3.1、575.3/4.2、2252.4/8.6 ms，仅用于查询计划诊断。这些数字来自本轮修改前 database 规范，早于职责重构，不作为当前实现性能或本次收益。

原始快照、限定文件清单、增量 diff、命令日志与验收结果保存在 [.tmp/probe-spec-refactor-20261203](../.tmp/probe-spec-refactor-20261203/)。共享工作区的其他会话同时改动过部分文件，增量快照可能含重叠变更；未覆盖或提交它们。


### 跨页面样板与启动图收敛（2026-12-03）

复核用户给出的第 3 类问题后，按生命周期和状态所有权直接迁移调用者。当前 API server 已退役，因此旧 `server/*/requests.rs` DTO 复制与响应包装问题不再存在；不为这些已删除的路径增加抽象。

- Shell 只在启动时创建初始 Library 路由及常驻基础实体，其余 12 个页面实体首次导航/打开时创建并注册导航订阅，访问后保留。搜索弹窗首次打开、延迟路由提交和重载均经过同一个创建入口；只读探针不创建页面。此处没有宣称 Library 的全部子实体或设置/账号等常驻基础设施也已延迟创建。
- 四个列表页的行级/批量添加歌单共享 ListActions 内的一个 picker。所有 picker（包括播放器、每日推荐、侧栏创建器）首次操作才创建；关闭、成功关闭及账号失效均停止 cover/like 观察，已接受的变更 waiter 保留。
- 五页的 InputState、规范化查询及投影请求由 TrackFilter 拥有，页面保留渲染/焦点引用、排序/数据源和滚动处理。SearchIndex 的检索/排序实现保持不变。Selection::complete 统一旧异步结果不能清空新选择会话的约束；两个本地批量 enqueue 共用完成调度。各域删除、部分成功、身份检查仍留在所属业务页，没有把全部 batch.rs 强制套入一个通用执行器。
- liked/cloud/online/daily/recent 的下载观察加 active 门控；常驻播放器继续更新。online 的一般展示通知、Collections 的刷新/新投影工作及关闭 Queue 的通知受可见性约束。重新进入读取最新状态，Library 内嵌的歌手专辑视图也接入 Collections 生命周期。账号失效仍可在隐藏态撤销旧意图；Home 复用 AccountView 的 revision 和 Changed 事件，不再创建临时服务订阅。
- 数据库 23 个文件原有 **132** 处连接锁转换收敛到 AppDatabase::connection，逐项核对原错误上下文完全保留，SQL 和 guard/事务作用域仍在原操作内。其他非连接缓存锁不在该合并范围。
- Jobs::spawn_prepared 先保留 supervisor 容量，再同步将准备操作入 control 队列，迁移账号、登录、NCM、导入歌单、在线队列、next、start_entry 共 **7** 个入口，删除额外 oneshot 接力。远程阶段、deadline、取消、身份/意图复核及最终 submit_wait 仍归业务调用者；已接受任务继续 drain。

验证：桌面 native-probe `cargo check`、本轮 debug 应用构建及 Windows runtime staging 均 exit 0。后台定向测试 **228 passed / 0 failed / 1 ignored**，桌面筛选/选择/每日身份相关测试 **12 passed / 0 failed / 1 ignored**；跳过项分别为 10 万曲库和 5 万筛选性能基准。源码格式及限定文件 diff 检查通过。

实际运行的 debug/native-probe EXE SHA-256 为 `96e6745ef28d042d374d9841155fb97c2dee5655d11a445a5db8fa20c885bb19`。9 首本地静音 WAV 的隔离 profile 下，**34/34 离线场景**完成状态检查和稳定窗口采集，覆盖首次进入各路由、设置、登录弹窗、歌手/专辑/文件夹/歌单、队列、全屏和桌面歌词；离线搜索的可恢复网络错误属于预期展示，不能解释为在线搜索成功。另实际操作核对：启动仅 Library 已初始化、picker=0；首次打开搜索只创建 Search；中文筛选、清空与离开/返回保留查询；行级首次添加创建 picker=1，批量添加复用该实例且歌单最终为两首；歌手专辑页重新进入、前进后退、在线本地 fixture 的过滤恢复；队列隐藏时由 9 首换成 2 首，重开立即显示两首。进程正常 **exit 0**，无采集器强制终止。见 [窗口拼图](../.tmp/mechanical-20261203/ui/scenarios-contact.png) 和 [验收清单](../.tmp/mechanical-20261203/validation.json)。

本轮共享 target 曾等待并行会话构建；应用与测试 feature 组合仍导致部分 debug 依赖重编译，应用构建总耗时含排队为 27m10s。未清空/迁移缓存，也未再跑全 workspace release。开始验证后仅 TrackFilter 测试 import 被并行会话显式化（另有行尾格式变化），最终应用/测试都在其后生成，其余 831 个记录的源码/构建输入哈希未变。此前已有的并行更改保留，结论对应本轮二进制与最终源码清单。

边界：这次验证使用 debug/native-probe 与 owned HWND 消息/PrintWindow，不代表物理输入、启动耗时或内存收益测量；真实在线登录/播放、云端增删/上传下载和主观听音未验收。原 release EXE 未重建，Release 功能补验节的证据仍只覆盖之前的冻结源码。未提交。



## 共享状态与设置维护成本收口（2026-12-03）

本轮按实际所有权重构，不以字段数或根模块数量作为拆文件目标：

- `SharedState` 的解码来源、公开曲目路径、metadata、cached loudness 合并为 player 私有的 `TrackIdentity`。读取使用同一记录；应用层清理和异步补全走播放器发布入口。metadata 捕获与回写都遵守 load → preload → identity 顺序，按加载代次、队列 occurrence 和路径拒绝过期结果。RT 回调继续使用原有原子发布协议。
- 删除 `AudioSettingsValues` 和 `AudioPlayer` 的 device/exclusive/dither/loudness 重复成员。desired/effective 直接使用 `EngineSettings`，仍按真实应用回执区分。27 项可编辑设置的 patch、模型路径和生效边界由一处声明生成；启动与修改共用穷举 actuator 分发。移除重复启动同步和无调用的 patch 包装入口；补齐 crossfeed cutoff、动态响度 transition 与补偿参考电平的正确映射。
- `Preferences` 的字段、默认值和通知范围在一处声明，生成结构体和变更比对。每项必须显式选择通知影响，已有全局观察者／按需读取项标为 Passive。
- 下载模型与状态转换归入 `download`，数据库生产代码不再反向导入 `application::downloads`。SQL／存储错误归持久层，编排、平台目录和文件副作用归应用层。下载与 NCM 复用同一个已下载文件验证入口。
- `Changes` 统一拥有版本通知与事件广播；播放流程不再回调 events 桥。URL 判断复用 `source_policy`。FM pool 与推进归 playback，心动队列归 queue，NCM 保留请求和解析；删除无人调用的直接 enqueue/play 路径。由此移除原列出的五组生产模块双向依赖。

`AppState` 仍是内部组合根，音频回调仍需要原子状态，页面仍可持有实体、订阅和任务。本轮没有将这些必要成员包装成另一套门面，也不以拆散大结构体声称解决耦合。验收以发布所有权、删除重复实现及行为回归为准。应用库首轮 900 passed / 0 failed / 6 ignored；随后 metadata 捕获、队列通知与相关模式流程定向复测 22 passed / 0 failed；桌面 native-probe 偏好／列表筛选回归 25 passed / 0 failed / 1 ignored。应用库与桌面 all-targets（含 native-probe）检查 exit 0；限定格式与差异空白检查通过。源码及命令记录保存在 [validation.json](../.tmp/state-settings-refactor-20261203/validation.json)。真实设备听音和原生视觉不由这些回归替代。


## 客户端架构收口（2026-12-03，续接复核）

用户在原聊天 `01a237a7-14f5-7540-82b9-bae9cad01245` 最后澄清：仓库是面向普通用户的播放器客户端。此前以“可能存在仓库外 API 消费者”保留通用宿主没有实际证据；构建、smoke、性能脚本的自引用也不能自行确立上游服务这一产品目标。以下旧轮次的宿主保留结论已被本节替代，历史测试数字只说明当时版本。

- 移除 `apps/api-server`、workspace/CI 构建入口、专属 CPU 变体脚本及 HTTP/WS smoke。GPUI 继续直接调用 `AppServices`；主动启用的本机 MCP 保留其明确的工具边界。
- 删除 `api-adapter`、NCM raw proxy、API 专用设备/DSP 归档表及读取接口，以及 WebSocket cadence、交付计数和写口。共享应用服务、业务数据和播放运行时按现有客户端调用保留。
- 删除旧 service 性能脚本、专属子门测试、HTTP 假播放器、独立服务格式 runner 及其包装矩阵；保留本地 PCM 生成器、参考播放器测量和 GPUI native-probe 采集。旧基线与原始报告保持历史身份，不声称 GPUI 指标与旧服务等价。
- `EffectService` 中只有设备枚举仍有客户端调用，已归入 `PlaybackService::devices`；移除其余 HTTP 专属操作、外部 IR 命令及合成内核状态。FIR EQ 数值回归迁到实际 EQ 发布入口，旧 external-IR bench 场景退役。
- 来源解析和播放加载链路已迁移为 `AppError`，保留数据库来源及 CUE/WebDAV/队列错误类别。
- 新建数据库不再创建两张 API 专用归档表；未改写用户数据库，现有 schema v4 文件可能保留无引用的旧表。本轮不新增迁移或兼容层。

本轮验证与边界：

- 工作区 `test --workspace --locked --offline --features sumi-desktop-gpui/native-probe`：**1,213 passed / 0 failed / 16 ignored**，exit 0。应用库为 898 项，桌面为 269 项，其余为工作区及集成 target；文档测试也完成。
- 首次全工作区测试暴露既有标签编辑夹具的启动扫描竞争；独立复跑也失败。该夹具手工发布成员关系，现通过启动前的本地扫描配置关闭自动扫描，保持夹具唯一写入者；最终回归通过。产品自动扫描行为没有修改。
- 性能工具验证：51 项 Python、8 项 Node 测试通过，Ruff 与 JavaScript 语法检查通过。
- `check --workspace --all-targets --features sumi-desktop-gpui/native-probe --locked --offline`：exit 0，无编译警告；覆盖桌面、MCP、bench 和其余 workspace targets。
- 本轮涉及的 46 个 Rust 文件按各自 crate edition 做限定格式检查通过。全 workspace fmt 仍有 18 个既有文件的格式差异；逐个 SHA-256 对照均与本轮开始字节相同，未扩大格式化。
- 两项真实输出设备集成测试通过（debug + native-probe，串行运行），exit 0：缓存清理保持播放/预载/seek/replay，以及嵌入式扫描/队列/播放/暂停/seek/歌词流程；后一项同时验证 live FIR/IIR 应用回执。
- `clippy --workspace --all-targets --features sumi-desktop-gpui/native-probe --locked --offline -- -D warnings`：exit 101，报出 10 条 lint，落在 9 个与本轮开始字节相同的文件（冗余字段名、无必要借用、较大的 enum variant、参数数量、Copy clone、测试模块顺序等）。[日志](../.tmp/client-architecture-20261203/clippy.log) 与 [源码哈希核对](../.tmp/client-architecture-20261203/preexisting-clippy-sources.json) 保留；本轮不宣称全仓质量门全绿。
- 本轮未执行完整 18 格式矩阵、UI 焦点/视觉或主观听音验收；历史服务基线不作为当前客户端的等价证据。

[本轮证据目录](../.tmp/client-architecture-20261203/) 保留初始工作区字节与哈希、初始失败日志、[最终工作区测试汇总](../.tmp/client-architecture-20261203/workspace-test-summary.json) 以及相对初始工作区的差异；未提交。Cargo.lock 移除 32 个包记录，新增 0、无依赖升级，音频引擎 pin 保持不变。


### Release 功能补验（2026-12-03）

用户要求试用 release 功能。本轮普通 release 通过 `scripts/build-desktop.ps1` 构建及 Windows 运行库 staging，exit 0；实际执行的冻结 EXE SHA-256 为 `bf60ec2eb5e713e8c7ead9d17d0b9f7e0f96ab250b625d990a17fa64df66a5f8`，未启用 `native-probe`。构建前后 1,409 个工作区文件哈希相同。使用仓库内独立 profile 和生成的本地静音 WAV，不接入用户账号。

- 正式版实际 GUI 操作 **12/12 组通过**：Windows 文件夹选择器导入 9 首、播放全部、暂停和 seek、下一首与 9 项队列、封面和全屏本地歌词、Dark 主题、中英文切换与设置搜索、重启保留曲库/主题/语言、本地筛选与喜欢、喜欢/歌手/专辑/文件夹视图、新建并加入本地歌单、标题栏正常退出。两次最终退出均为 exit 0，未由采集器强制结束。见 [GUI 清单](../.tmp/release-functional-20261203/production-ui-summary.json) 和 [页面拼图](../.tmp/release-functional-20261203/production-clean-restart/routes-contact.png)。
- 本轮生成的默认 feature release 桌面测试程序：**265 passed / 0 failed / 7 ignored**。随后串行执行其中 6 项：设备播放与缓存清理 2 项、本机 MCP 搜索/播放/暂停/seek/端口释放 1 项、DWM 封面 1 项、SMTC 元数据生命周期 1 项、隔离桌面的全局热键冲突/注销 1 项，全部 exit 0。设备集成覆盖实时 FIR/IIR 应用回执。合计 **271 passed / 0 failed / 1 未执行**，剩余为显式 5 万曲目投影性能基准。
- 测试 EXE SHA-256 为 `6991f8c0e1617f4d3090f138dc6a69f84aa59da4545f5783217ac1af4cb94025`，12:54 构建完成。直接执行冻结测试 EXE 时仍通过仓库脚本设置 Cargo home 和测试临时目录；热键运行留有隔离桌面、无前台切换、无残余子进程回执。
- 原先追加的 `test --workspace --release --locked --offline -j 1` 扩大了验证范围，测试 feature 组合和额外测试/示例 EXE 带来依赖重编译及逐目标 ThinLTO。用户质疑重复“首次构建”后，停止这次尚处编译阶段的工作区命令（exit 15，未执行工作区测试），改用已生成的桌面测试程序完成上述检查。**不宣称全工作区 release 测试通过**；普通应用 release 构建此前已经成功。
- 正常退出可记录两条 stop/shutdown 向已关闭音频命令通道发送的警告；观察到重复关闭路径，进程仍正常 exit 0。本轮未修改产品实现。最初采集器使用部分 preferences JSON 和 `WM_CLOSE` 分别触发配置回退与隐藏窗口，已纠正采集方式后重验，不计作产品功能失败。
- 修正可视采集场景中“关于”页的旧分类索引 `13 → 11`，与当前 12 个分类一致；只做配置核对，本轮没有执行完整 34 场景视觉采集。也未构建采集版、运行 18 格式矩阵、六场景音频健康采集、播放中标签替换设备测试或主观听音。

边界：GUI 使用 owned HWND 消息和 PrintWindow，不能替代物理输入/焦点/合成器验收；静音素材不能证明听感；在线登录、在线播放、云盘上传下载、WebDAV 未验收。13:15 起检测到并行会话修改播放状态、EQ 等源码，发生在本轮正式版和桌面测试程序生成之后；这些后续改动不在本轮结论内，未覆盖或回退并行工作。收尾核对 `target/release/sumi-desktop-gpui.exe` 仍与上述正式版哈希相同，无需再次构建或覆盖。

[完整补验证据](../.tmp/release-functional-20261203/validation.json) 保留构建来源、哈希、测试分母、退出码、首次采集纠正和工作区漂移清单。未提交。

日期：2026-12-01 起，追加复核至 2026-12-02。对象：`D:\AI\AudioPlayer` 当前工作区，包含未提交修改。T1–T30、T31–T39 和本次 T40–T44 的职责重构及定向验证已完成，结果见下。历史问题证据保留各轮重构前源码定位，当前职责落点以实施栏为准。

**审查重点：代码能否让维护者用较少概念理解行为，并将一次业务变化限制在少数明确的职责内。发现 bug 不是认定坏味道的前提，测试通过也不能证明设计简洁。**

上一版将异常路径、CI 和回归测试放在中心，偏离了这次审查目的。本版重写为职责、重复、抽象、表达和状态建模的评价。原结果保存在本机 [原始附录](../.tmp/code-smell-audit-20261201/initial-bug-oriented-report.md)，供追溯使用。

## 本轮职责重构：T31–T39

用户补充的九项继续按所有权和变化原因处理。T31–T39 已完成职责重构、定向验证和最终调用方编译。共享工作区的另一会话同时将 `sumi-app` / `audio-server` 更名为 `sumi-application` / `api-server`，本轮沿用新路径；该包迁移不计为本轮重构成果。

| 项 | 原有维护成本 | 本轮职责边界 |
| --- | --- | --- |
| T31 · 高：曲库页面协调器集中 | [重构前 LibraryView](../.tmp/code-taste-sixth-20261201/baseline/apps/desktop-gpui/src/library/mod.rs) 同时拥有路由、过滤、文件夹、选择、拖拽与数据刷新。 | [LibraryView](../apps/desktop-gpui/src/library/mod.rs) 负责路由、标题、布局与实体协调；[Tracks](../apps/desktop-gpui/src/library/tracks/mod.rs) 拥有搜索/虚拟行/选择/拖拽及批量操作，[FolderBrowser](../apps/desktop-gpui/src/library/folders.rs) 拥有树与路径交互，[Source](../apps/desktop-gpui/src/library/playlist/source.rs) 拥有歌单读取和目录投影。路由配置、隐藏和恢复为明确操作；弹层状态归 Tracks，页面负责挂载。 |
| T32 · 高：本地扫描贯穿整条流水线 | [重构前扫描](../.tmp/code-taste-sixth-20261201/baseline/crates/sumi-app/src/application/analysis/library_worker.rs) 混合遍历、CUE、探测、封面、写库与收尾。 | [协调层](../crates/sumi-application/src/application/analysis/library_worker.rs) 拥有线程、背压、进度、全部 join 与最终发布；discovery 发现路径，ProbeContext 只读取快照并准备媒体/封面，cue 只准备 CUE 结果，writer 在取消屏障与版本复核后批量提交。运行时对账留在协调层。 |
| T33 · 中高：WebSocket 会话跨分支状态 | [重构前会话](../.tmp/code-taste-sixth-20261201/baseline/apps/audio-server/src/server/ws_handlers.rs) 在同一循环处理连接、事件、设置、滞后恢复与遥测。 | `Connection`（已随宿主退役） 拥有连接与收发寿命；ApplicationEvents 拥有事件投影和有界恢复；TelemetryFeed 拥有定时器、空闲降频和增量状态。事件通过具名 Update 请求重置预加载提示；发送成功后才记交付计数。 |
| T34 · 中：playback 聚合多个业务域 | [旧 library_domain_handlers](../.tmp/code-taste-sixth-20261201/baseline/apps/audio-server/src/server/playback/library_domain_handlers.rs) 混合分析、历史、曲库、歌单、资产和扫描。 | `server`（已随宿主退役） 直接注册 analysis、assets、library、listening、local_playlists；各域拥有请求类型及路由声明。playback 保留播放、输出与队列。删除旧聚合文件和转发入口，137 个方法/路径声明集合保持一致。 |
| T35 · 中：搜索借页面构造提取元数据 | [旧设置构造](../.tmp/code-taste-sixth-20261201/baseline/apps/desktop-gpui/src/settings/mod.rs) 依赖隐式 SearchMetadataMode。 | [Setting](../apps/desktop-gpui/src/settings/descriptors.rs) 是类别、文案、父项、可见性与可用性的单一事实；各类别声明后同时供 UI 与搜索消费。[SearchIndex](../apps/desktop-gpui/src/settings/search.rs) 只读取描述并处理语言/动态变化；当前类别才构造控件。不再切换模式重跑隐藏页面。 |
| T36 · 中：元数据匹配混合 UI 与准备流程 | [重构前 matching](../.tmp/code-taste-seventh-20261201/baseline/apps/desktop-gpui/src/metadata_editor/matching.rs) 同时绘制、请求、排序、准备资产和改草稿。 | [匹配协调器](../apps/desktop-gpui/src/metadata_editor/matching.rs) 只协调编辑器任务和过期结果；candidate 拥有具名匹配目标/排序规则，search 返回绑定账号的候选集合，preparation 返回完整已验证 Patch，view 负责展示。Draft 拥有相对原字段的合并语义。 |
| T37 · 中：曲库数据库混合视图规则 | SQL/行映射/缓存与 Unicode 搜索、排序、文件夹、分组及读取策略交织。 | [数据库](../crates/sumi-application/src/app_database/library_media.rs) 只拥有 SQL、原始事实、事务和 revision 缓存；[library_catalog](../crates/sumi-application/src/library_catalog.rs) 拥有路径/文件夹/查询/分组规则；[应用读取](../crates/sumi-application/src/application/library/catalog.rs) 选择直接分页或完整快照。保留可见性 SQL、页快照一致性与冷缓存流式汇总，删除旧数据库视图 API。 |
| T38 · 中：音频线程混合两套生命周期 | 输出设备/watchdog/停放流与活动/待切换流式会话、延迟安装、producer 回收共用运行时对象。 | [OutputController](../crates/sumi-application/src/player/audio_thread/output.rs) 拥有设备/协商/停放流/watchdog；[StreamingSessions](../crates/sumi-application/src/player/audio_thread/sessions.rs) 拥有活动/待切换会话、延迟安装、发布重试及 producer 回收。[主循环](../crates/sumi-application/src/player/audio_thread.rs) 协调命令与关闭顺序，保持 publication 锁范围；删除始终 Continue 的启动返回值。 |
| T39 · 中：WASAPI 多条阅读路径混杂 | 样本编码、采样率候选、设备协商、worker、seek 与最终 noise shaping 混在大型实现中。 | [wasapi_output](../crates/sumi-application/src/wasapi_output.rs) 拥有命令、worker、握手与 seek 顺序；[device](../crates/sumi-application/src/wasapi_output/device.rs) 拥有设备/协商/端点，[conversion](../crates/sumi-application/src/wasapi_output/conversion.rs) 拥有重采样、剩余样本、noise shaper 与复用缓冲，[encoding](../crates/sumi-application/src/wasapi_output/encoding.rs) 明确 Float32/PCM 编码。移除无用包层和假平台实现。 |

### 边界补充：WebSocket 指标、MCP 参数 schema 与曲库语义

后续复核发现 T33 拆分会话后，WebSocket 采样调度与事件投影由 API server 的 telemetry adapter 拥有；应用层仍拥有共享诊断契约中的 cadence 参数和交付计数，adapter 在成功发送后记录计数，`/diagnostics/runtime` 返回应用层快照。MCP 工具约束也曾分别维护 schema JSON 和 Serde 参数类型；现由运行时参数类型生成 schema，调用仍执行范围和有限值检查。`PlaybackMonitor::read` 返回不可变遥测且不暴露 player；启用 `api-adapter` 时，adapter 通过独立方法记录成功交付。

曲库语义复核发现 GPUI 与 application 分别维护搜索字段和艺人分隔规则。`library_catalog` 现拥有共同字段集合与艺人名拆分；GPUI 保留可取消的后台索引、路由/文件夹筛选及展示排序。应用查询与桌面仍各自采用其适合的查询操作符。

本轮验证（测试用于验证行为边界，不作为设计评分）：

- `sumi-application` 定向组：78 通过、0 失败，覆盖本地扫描/CUE、调度取消与 join、数据库页/快照一致性、Unicode/CUE 投影、流式会话及 WASAPI。
- WASAPI 收尾补验：19 通过、0 失败，覆盖最后的协商返回值与平台边界简化；与应用 78 项组重叠，不合计为独立测试数。
- 桌面定向组：22 通过、0 失败、1 忽略；忽略项为既有 5 万行性能基准。覆盖歌单投影、文件夹/根管理、过滤、设置索引与候选准备。
- HTTP/WS 与迁移后环境配置：16 通过、0 失败。旧包名下较早的 15 项结果保留，和本组重叠，不重复计数。
- `sumi-application`、`sumi-api-server`、`sumi-desktop-gpui` 的 `--tests` 调用方检查通过，含 `native-probe`；MCP 依赖同步编译。
- 114 个设置项类别/定位键与 137 个 HTTP 方法/路径对照完整；翻译键检查通过。限定格式检查、差异空白与报告链接检查通过。

并行包迁移的服务端环境配置曾因两个解析函数仍为 crate 私有、默认 EQ helper 跨 crate 不可见而失败。已公开实际复用的解析函数，并直接读取 `EngineSettings::application_defaults()` 的 EQ 字段；没有复制解析规则或新增兼容入口。初次失败日志保留。曲库旧 100k 性能基准未重跑，本轮不宣称性能提升；raw facts 与旧完整投影 helper 的计时口径也不同。

本轮证据保存在 [T31–T35](../.tmp/code-taste-sixth-20261201/) 与 [T36–T39](../.tmp/code-taste-seventh-20261201/)；[最终验证清单](../.tmp/code-taste-seventh-20261201/validation.json)、[职责重构差异](../.tmp/code-taste-seventh-20261201/incremental.diff) 和 [当前文件哈希](../.tmp/code-taste-seventh-20261201/final-hashes.json) 覆盖 T31–T39。当前未做真实音频设备、上游请求或原生视觉验收，不以静态检查声称这些边界已经验证。

### 本次复核后的最终收口

- NCM provider 操作统一通过 `NcmRequestRunner`；心动退出由专用入口控制。删除没有调用方的公开 `AudioPlayer::queue_next` 转发口。
- GPUI 曲库快照的跨域联合发布限定在当前播放身份下更新歌词与封面；一般快照写入口仅留在 service adapter 内部。
- GPUI 与 `library_catalog` 共用曲目搜索字段及艺人拆分规则。桌面保留后台可取消索引与路由筛选，艺人组按共享规则拆分；本地搜索新增文件名和文件夹标签匹配。
- 删除根级桌面 `model` 模块和重复 benchmark target，修正旧测试命令、WebSocket 消费者注释及采样职责说明。
- 本次最终验证：`sumi-application` 911 通过、6 忽略；`sumi-api-server` 65 单测及 1 个 adapter 集成测试通过；`sumi-mcp` 3 通过；桌面 release 测试 258 通过、7 忽略。全 workspace `fmt --check` 和差异空白检查通过；桌面 release 测试目标编译通过。

### 再次复核后的收口：T40–T44（2026-12-02）

用户要求按最易维护的边界直接重构，删除旧入口，不保留兼容层。本次只处理复核确认的职责泄漏和局部重复，没有把语义不同的路径规则机械合并。

| 项 | 重构后的职责边界 |
| --- | --- |
| T40 · 中：心动模式直接提交并启动队列 | [heartbeat.rs](../crates/sumi-application/src/application/ncm/heartbeat.rs) 保留 NCM 种子、推荐、账号及首流解析；[queue/playback.rs](../crates/sumi-application/src/application/queue/playback.rs) 的 `QueueService` 有序提交操作统一负责待预载撤销、队列替换/归属、随机播放设置、失效发布和启动。普通 `replace_and_play` 复用同一提交操作。 |
| T41 · P3：通用搜索索引执行本地目录过滤 | [track_filter.rs](../apps/desktop-gpui/src/track_filter.rs) 不再引用本地曲库类型；它只在原可取消后台任务里调用无领域模型依赖的索引限制。路由/文件夹投影留在 [local_catalog.rs](../apps/desktop-gpui/src/local_catalog.rs)，UI 线程不遍历整库，也不重建归一化搜索文本。`Tracks` 按值比较 `TrackScope` 和 library snapshot identity，再用 revision 校验异步任务；重建闭包不会误清排序缓存。 |
| T42 · P3：本地 scope 携带无用查询字段 | 将 `local_catalog::TrackFilter` 改为 `TrackScope` 并删除 `query`；查询文本只由交互过滤器持有，测试辅助查询显式接收参数。 |
| T43 · P3：投影状态暴露过宽的闭包写口 | [service_adapter/state.rs](../apps/desktop-gpui/src/service_adapter/state.rs) 的播放、曲库和歌词写入收窄至 service adapter 内部；当前只有 `service_adapter::reads` 的投影服务写入。 |
| T44 · P3：NCM 请求上下文重复组装 | [ncm.rs](../crates/sumi-application/src/application/ncm.rs) 私有 `RequestContext::capture_account` 统一账号、client、cookie、revision 和播放意图快照；队列会话复用该捕获后执行专属 owner/expected 检查，评论仍保留自身 provider、取消与 deadline 生命周期。 |

T40–T44 再次复核收口：移除 `QueueSession` 对账号/client/cookie/revision 的重复组装，并让 GPUI 以显式 scope revision 识别异步筛选结果，删除两处闭包指针比较 helper。定向验证为 `sumi-application` 911 通过、6 忽略，`sumi-api-server` 65 单测及 1 个 adapter 集成测试通过，`sumi-mcp` 3 通过，`sumi-desktop-gpui --release` 258 通过、7 忽略；workspace `fmt --check` 和 `git diff --check` 通过。未执行真实音频设备、上游网络或原生视觉验收。

独立品味复核没有确认到 P1/P2。剩余低严重度取舍为：[GPUI 筛选](../apps/desktop-gpui/src/track_filter.rs) 用 `local_album` 控制本地唱片分组投影，带入一项局部展示语义；`API runtime diagnostics`（已随宿主退役） 在窄 wire adapter 中将传输指标补入 JSON `Value`，静态类型约束较弱；[MCP 参数](../crates/sumi-mcp/src/tools.rs) 的 schema 与运行时校验重复声明范围，前者描述客户端契约，后者负责执行期拒绝。当前规模下这些取舍比新增通用抽象更直接，暂不扩大重构。

### 历史判断（已被客户端架构收口替代）：独立 HTTP/WS 服务

`apps/api-server` 仍是仓库支持的独立服务入口：根 README 说明可单独构建 `audio_server.exe`，`scripts/build_all.ps1` 与 CI 构建该目标。跨层 smoke 会启动真实二进制并验证鉴权、HTTP、WebSocket、播放及诊断；`tools/performance/scripts/service/` 的命令也会启动或连接该服务。它们证明服务实现和对应路由仍被仓库验证工具实际执行。文档引用证明接口有记录，不等于运行时调用。

137 是 Actix 方法/路径声明数。`http_contracts.rs` 的清单测试校验总数、唯一性和少数关键路由，不是 137 条逐路由请求覆盖；性能和 smoke 同样只覆盖各自使用的路由。静态搜索没有 GPUI 调用，只能说明桌面端走进程内 `AppServices`，不能据此删除独立服务或推断暴露路由没有外部消费者。后续删路由需按独立服务契约、实际脚本/测试覆盖及弃用边界逐条判断。

### 前轮债务清理与验证（保留宿主结论已被替代）

- 保留 `apps/api-server` 独立 HTTP/WS 服务及 NCM raw adapter。构建脚本、CI、smoke 和 service 性能工具仍启动或连接该服务；GPUI 使用进程内 `AppServices` 是另一条生产入口。对没有仓库内显式请求调用的单个路由，当前证据只支持将其列为外部契约审查候选，尚无 API 弃用决定。
- 播放引擎删除确认无生产发送者的 `EnsurePlaybackProgress` 与 FIR 命令处理、无生产写入的 DSP pending-chain 轮询、不可达的后台响度处理和无生产写入的诊断原子量。保留独立可达的外部 IR 命令、曲目响度分析和诊断端点；同步移除稳定性工具中已退役的 recovery 计数门槛。
- 数据库边界将 NCM 账户、每日归档、听歌活动、在线曲目来源、WebDAV、CUE、标签编辑和曲库写入迁为 `DbError` 或携带数据库错误的领域类型，并在应用服务处映射 `AppError`。`playback/load` 旧字符串错误链仍会字符串化 `ListeningError` 和 `CueSheetError`，本轮未扩大到整条播放 API 的签名迁移。
- 基准参数统一经过共享 parser。`--check` 运行确定性完整性/质量检查；本地候选与相对阈值由显式 `--candidate-regression-check` 运行；未校准绝对预算的 bench 不接受 `--gate`。删除替代实现的 WebSocket fanout bench，将本地模拟扫描 bench 命名为 `backend_library_scan_probe`，另行标注 `queue_sparse_projection_probe`。复核原统计口径后，HEAD 23 个 bench 共 15,413 行，手写解析 `--enforce` 的是 13 个，原先 15,490 行和 14 个的统计不符合当前 HEAD。
- 性能工具仍保留两种格式验证入口并在 README 中说明测量对象：`dsp_formats.py` 启动独立 HTTP 服务，GPUI `dsp-format-matrix` 启动桌面进程；两者各测 18 次格式转换，运行边界不同。当前通过的是工具单测，未在真实音频设备运行 GPUI 矩阵。
- 焦点恢复已统一到 `FocusRestore` 的焦点所有权与延迟恢复状态；移除未发布应用的 `fullscreen_cover` 布尔兼容别名和 Playlist 的无消费者反序列化别名。GPUI 单测通过，真实 UI 焦点时序未做桌面运行验收。

本轮验证：`sumi-application --lib` 903 通过、6 忽略；`sumi-api-server --lib` 65 通过；`sumi-desktop-gpui` 265 通过、7 忽略；应用、API server、GPUI all-targets 与 bench all-target 编译检查通过。性能工具验证 54 项 Python 测试、13 项 Node 测试、Ruff 和 JavaScript 语法检查通过。全工作树 `git diff --check` 通过。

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
| 标签编辑的发布与索引事务 | 独立媒体提交锁协调扫描校验与标签替换；SQLite writer 仍保护最终授权与索引事务。索引重试保留文件已保存语义。 |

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

T1–T44 均已实施，当前职责落点和验证边界见各轮实施栏。重构围绕变化原因、状态语义与依赖方向，不按文件长度拆分。

前轮扫描用于定位候选，本轮重点追读上述模块，不冒充对 21 万行逐行完成品味验收。历史测试仅作为功能背景：1,239 通过、16 忽略。T1–T25 的定向验证结果见对应章节；T26–T30 的编译、应用与桌面定向验证见前轮实施栏；T31–T39 见上一实施栏；T40–T44 见再次复核栏。测试结果不用于给设计打分。
