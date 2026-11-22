# CUE 设计草案

2026-11-14；Phase 1，未批准实施。[PRD](<./prd.md>) 不缩减；证据与参考限制见 [研究](<./research/splayer-next-research-20261114.md>)。

## 架构边界

`本地扫描 → CUE解析/物理资源索引 → 虚拟分轨+membership事务 → typed媒体引用解析 → 核心受控范围播放 → 应用事件桥 → GPUI/歌词/系统媒体投影`

- CueSheet标识canonical文档；PhysicalAsset标识实际音频；CueSegment拥有stable key、文件引用和75fps整数起止。虚拟path仅为标识，不可传给磁盘删除/canonicalize。
- 既有单文件ID/在线TrackId保持不变；增加分轨映射表与更外层媒体引用解析边界，不把CUE伪装成新在线provider。与媒体服务器/插件任务共同审核MediaRef，不建立三个互不兼容的queue来源系统。
- 优先增量schema扩展而非改写历史基线：存文档版本、音频版本、track key、start/end tick和display metadata，membership引用虚拟媒体项。迁移保留原喜欢/队列/歌单/历史；库视图隐藏有有效分轨的容器，物理资源继续可供解析。

## 解析与扫描

有界字节/轨数；BOM/严格UTF-8/探测及用户编码覆盖，GB18030/Shift-JIS真实fixture。支持多FILE，INDEX00/01、重复编号/缺INDEX/逆序区间/越界显式诊断。引用文件受本地库授权约束，不容许CUE诱导读任意磁盘路径。

扫描依赖cue+音频共同版本，变更同一事务更新分轨，取消/不可达/部分错误不清旧项。一个音频多cue的重复与删除需定义稳定所有权。移除一个cue不直接删除容器；磁盘删除必须显式告知影响全部分轨。

## 核心范围契约

这是跨仓先决能力，不在GPUI按位置轮询切歌。核心decoder/播放器持有 `[start_frame,end_frame)`，输出前完成起点定位、终点截断与相对clock；应用桥收到片段结束并执行队列。seek clamp到片段并保留seek revision；duration/position/统计/系统媒体全部为片段语义。

同物理资产相邻连续段使用同decoder流的边界交接或经过等价验证的预载方式，断言与整轨PCM拼接一致。不可相邻/随机选择走新的受控range load。重复、暂停/恢复、AB、变速、手动next、迟到预载、AutoMix都不能越过有效范围。实时线程不新增锁/分配/I/O。

## 横向消费者

- 歌词：物理时间减start、范围外过滤、同片段偏移持久化。
- 响度/AutoMix：缓存含asset+segment+版本，不误复用全盘分析；不支持时显式禁用该能力但保留未完成需求。
- 编辑：参考对CUE隐藏物理标签入口；需要编辑CUE文档的产品意图另评审，不把单曲patch写整张专辑。
- UI沿普通库/专辑/队列行和播放器，只替换元数据、段时长/进度；无独立CUE页面。多FILE/编码覆盖/pregap提示无参考界面，需评审。

## 产品语义（2026-11-20 用户确认）

- INDEX00 到 INDEX01 的 pregap 归前一轨；单独点播从 INDEX01 开始，保持与参考播放器的常规分轨边界一致。
- TRACK 01 的 INDEX00 隐藏音频不作为普通曲目入库。物理音频仍保留，扫描和移除 CUE 不删除源文件。
- 编码先识别 BOM 和严格 UTF-8，再识别 GB18030 或 Shift-JIS。无法可靠区分时要求用户显式选择编码，不以有损替换静默解析。
- PRD 的多 FILE、INDEX00、Shift-JIS 和严格无缝要求全部保留；单文件原型只确定工程顺序，不作为隐性延后或归档理由。

## 回滚与发布

先离线fixture验证schema和核心范围，再连UI；数据库迁移前隔离备份。若需回滚到不识别segment的版本，禁止把虚拟path当文件播放；明确版本兼容/停止升级策略。核心提交/pin与应用迁移作为配套发布门，不能只部署一边。
