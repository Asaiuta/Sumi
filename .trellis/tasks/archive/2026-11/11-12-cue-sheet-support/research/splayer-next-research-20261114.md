# CUE：SPlayer-Next 对照调研

2026-11-14；Phase 1 调研草案，未批准实现。[C] 源码确认，[I] 建议，[R] 待实测。
基线：AudioPlayer HEAD `fb69f4d022f6a642690aee105784d355d9c17ee1` 当前工作树；SPlayer-Next `a8716df8f1a2cd08db3307ad592669df24bc05f4`。未构建、未运行、无上游账号流量。用户本轮指定参考源码；截图仍需相应二进制身份。

## 1. 本项目不是补一个解析器就能交付

- [扫描扩展名](<D:/AI/AudioPlayer/crates/lyne-app/src/application/analysis/library_worker.rs#L1044-L1067>) 不包含 CUE。
- [基线表:26–45](<D:/AI/AudioPlayer/crates/lyne-app/migrations/001_baseline.sql#L26-L45>) source_path 唯一，一路径一媒体项，无片段偏移。其他迁移/应用调用仍以 media_id、source_path 贯穿队列、歌单和历史。
- [media_items.rs](<D:/AI/AudioPlayer/crates/lyne-app/src/app_database/media_items.rs>) 从物理路径派生 media_id；[queue_entries.rs](<D:/AI/AudioPlayer/crates/lyne-app/src/app_database/queue_entries.rs>) 仍保留路径身份。在线 [TrackId](<D:/AI/AudioPlayer/crates/lyne-app/src/track_id.rs#L8-L18>) 只有 NCM/QQ/酷狗，不应把本地分轨塞进在线 enum。
- 实际核心 pin 为 `be7dad2`，见 [Cargo.toml:86–90](<D:/AI/AudioPlayer/crates/lyne-app/Cargo.toml#L86-L90>)；[MediaLocation](<D:/Rust/.cargo/git/checkouts/audio-engine-core-2691053c61a1ee80/be7dad2/src/decoder/source.rs#L124-L150>) 只有 Local/Http，没有区间开源契约。[C]
- 普通播放结束/预载/历史由应用事件桥负责，必须没有 UI 订阅者仍工作。不能在 GPUI 里按 33ms 轮询到终点切歌来声称精确范围或无缝。[I]

## 2. 参考的真实能力与限制

| 范围 | 代码证据 |
|---|---|
| 稳定虚拟路径 | [cue.ts:37–49](<D:/AI/SPlayer-Next/electron/main/services/cue.ts#L37-L49>) `cue://{cuePath}#track=NN`；与真实 cue/audio 路径及毫秒起止分存。 |
| 解析语义 | [cue.ts:64–121](<D:/AI/SPlayer-Next/electron/main/services/cue.ts#L64-L121>) 75fps；仅 INDEX 01，忽略 INDEX 00；支持文件/轨级标题艺人。内部 state 可以读多个 FILE，但公共接口 [132–155](<D:/AI/SPlayer-Next/electron/main/services/cue.ts#L132-L155>) 明确拒绝非单文件。 |
| 编码 | [encoding.ts](<D:/AI/SPlayer-Next/electron/main/utils/encoding.ts>) BOM UTF-8/UTF-16，严格 UTF-8，最后 GB18030。没有 Shift-JIS 自动探测，不得误写为已支持。 |
| 扫描 | [scanner.ts:58–143](<D:/AI/SPlayer-Next/electron/main/services/scanner.ts#L58-L143>) 先依赖容器音频记录得时长，CUE mtime 未变可跳过；解析失败保留旧分轨，不可达根不删。 |
| 整轨去重 | [library IPC:53–62](<D:/AI/SPlayer-Next/electron/main/ipc/library.ts#L53-L62>) 整轨仍存在数据库供读取，但向 UI 列出时隐藏被引用容器。PRD 的“不重复入库”要明确为显示/可播放项去重，而非必须删去物理资源记录。 |
| 起点与相对时间 | [player IPC:67–95](<D:/AI/SPlayer-Next/electron/main/ipc/player.ts#L67-L95>) 时间换算；[628–658](<D:/AI/SPlayer-Next/electron/main/ipc/player.ts#L628-L658>) 先不 autoplay，seek 起点再 play。 |
| 终点 | [events.ts:132–136](<D:/AI/SPlayer-Next/src/core/player/events.ts#L132-L136>) 在前端位置事件到相对时长前 250ms 调 finishCurrentTrack。存在分轨功能，不构成 sample-accurate/gapless 的证据。 |
| 标签编辑 | [行菜单:118–122](<D:/AI/SPlayer-Next/src/composables/useTrackMenu.ts#L118-L122>) 对 CUE 隐藏编辑入口。 |

## 3. UI 对齐清单

复用普通库/专辑/队列行，不另造“CUE 管理页”；展示 CUE 的标题、艺人、专辑、轨号和片段时长，普通封面/播放态样式。播放条/歌词/系统媒体控制显示片段相对时间与片段时长，seek 不能跳出该段。菜单与单曲字段能力一致，隐藏物理文件标签写入，打开文件位置指向实际容器或 cue 的约定需在交互评审确认。[I]

参考只有已有列表/播放器的分轨投影，没有多 FILE、INDEX00、编码选择、CUE 标签编辑的独立 UI 可照。运行截图需包含同一分轨、paused/playing/seek/末尾、同专辑列表、切到相邻段；现阶段没有截图。[R]

## 4. 推荐设计边界

1. 物理资产、CUE 文档与虚拟分轨分层：虚拟 ID 由 canonical cue 身份 + 稳定轨键派生；数据库保留物理路径与范围，不让 `cue://` 进入 `canonicalize`、HTTP 或磁盘删除路径。处理同编号、多 FILE、同音频被多 cue 引用的冲突。
2. 时间用 75fps 整数 tick 作为解析真源，打开时映射采样帧；不每次 float/ms 来回舍入。区间 `[start,end)`，校验负值、越界、不递增/重叠、缺 INDEX01、损坏/缺失 FILE。
3. 解析、虚拟行和根 membership 在同一提交边界更新；对不完整/不可达扫描保留旧数据，不误删历史。增量依赖同时包括 cue 与物理音频的版本，不能只看 cue mtime。
4. 外部核心提供有界区间播放/结束与相邻同资产无缝切换契约，再由应用桥驱动相对 clock、重复/洗牌、预载。GPUI 不拥有终点行为。跨仓先做能力原型，不把轮询降级包装成通过 R4/R5。
5. 段间连续播放应验证 PCM 无漏/重样；暂停、seek、手动下一首、AB/变速、自然结束、重叠混音要共享有效片段边界。乱序队列仍用独立范围加载。
6. 清理语义区分移除虚拟项与删除真实音频；删除整轨会影响所有分轨，必须阻止静默级联磁盘删除。封面共享资源身份与分轨显示身份分离。
7. 响度/AutoMix 缓存 key 含 segment 身份与范围版本，不能误用整张专辑的分析。歌词物理时间减 start，过滤片段外行；历史/统计时长是片段有效听音。规则未实现的能力明确禁用并保留需求，不擅自删范围。

## 5. 保留的超参考需求与产品问题

- R1 多 FILE、INDEX00、Shift-JIS；R5 相邻段严格无缝；R6 的完整语义全部保留。
- 推荐先打通单文件身份/核心区间作为工程第一阶段，再按原 PRD 完成扩展；不是同意延后或允许提前归档。
- INDEX00 的 pregap 归属需要用户决定：推荐连续专辑播放保留间隙、单独点播从 INDEX01 起，明确 HTOA/隐藏轨策略；另一选项是全部按 INDEX01 切段、间隙归上一曲（更接近参考）。
- 编码无法无歧义“自动检测”；推荐 BOM/严格 UTF-8 + 探测置信度 + 用户覆盖，不能把日文误译为 GB18030 后无提示保存。

## 6. 验证计划

- 解析器 fixture：单/多 FILE、重复编号、75fps 边界、INDEX00/01、未知命令、缺文件、UTF BOM/GB18030/Shift-JIS、非法路径/编码；大 CUE 有字节/轨数上限。
- 数据迁移：保留原单文件 ID；CUE 重扫/编辑/消失、根重叠与删除、喜欢/歌单/队列/历史跨重启，容器不重复展示。
- 核心离线 PCM 参考：精确起止/seek，相邻段连接与整轨参考一致；不以“听起来没断”取代采样断言。
- 应用桥无订阅者、迟到预载、自然结束与用户切歌竞态、隐藏到托盘后仍正确。
- 最终跨 workspace + 外部核心测试及原生实际输入/成对截图；本轮全部未执行。
