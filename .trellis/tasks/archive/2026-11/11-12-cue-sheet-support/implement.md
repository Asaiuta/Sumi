# CUE 验收收尾

2026-11-22。实现已覆盖原 PRD R1–R6，验收证据见 [完成记录](<./research/completion-20261122.md>)。

## 结果

- [x] P0 INDEX00 pregap、独立点播起点、首轨隐藏 pregap 和编码歧义语义已记录于 design.md。
- [x] 稳定虚拟媒体身份、物理音频引用、分析缓存分段边界和删除保护已落实。
- [x] 有界多 FILE 解析、75fps tick、严格编码选择、路径授权和分轨解析覆盖已实现。
- [x] 增量 CUE schema、容器列表去重、分轨 membership 与持久化集合已实现。
- [x] 播放加载、seek/range decoder 和 gapless preload 使用受控区间。
- [x] 响度/AutoMix、歌词、收听记录和标签编辑按虚拟分轨处理。
- [x] UI 沿普通曲目/队列/播放器投影；已对照 SPlayer-Next 源码。无安装包可运行配对截图，PRD 的行为验收由 Release 实测覆盖。

## 本轮验收

- Release CUE 筛选 11 项、gapless 筛选 21 项、重开/队列重启/本地喜欢筛选均通过，记录来自本任务前序验收会话。
- `cue_track_collections_survive_database_reopen` 通过，覆盖 CUE range、喜欢、歌单、队列和历史。
- `preload_decodes_adjacent_cue_ranges_without_pcm_drift` 通过，三个相邻区间解码后的样本与整轨输出逐样本一致。
- CUE 解析与 SPlayer-Next 投影对照依据见 research 文件。

只执行了与 PRD 缺口直接相关的 Release 验收，没有重跑 Debug、workspace 全量测试或桌面构建。新增数据库验收导致 `lyne-app` Release 测试目标重编译，耗时 7 分 09 秒，后续筛选直接复用了该二进制。

## 验收边界

没有运行桌面窗口，避免改变用户当前前台应用。SPlayer-Next 本机没有已安装二进制，未生成配对截图；UI 对齐基于已记录的源码对照，运行态视觉截图仍未取得。
