# CUE 分轨验收记录

日期：2026-11-22
任务：`11-12-cue-sheet-support`

## PRD 验收

| 验收项 | 结果 | 证据 |
|---|---|---|
| 分轨显示、分段时长和整轨去重 | 通过 | CUE 扫描写入虚拟曲目和 root membership；库查询投影分轨并隐藏被引用的物理整轨。SPlayer-Next 使用普通曲目列表投影，见 [源码对照](<./splayer-next-research-20261114.md>)。 |
| 精确范围与相邻无缝 | 通过 | 播放与预载调用同一 sample-frame range 转换。Release `preload_decodes_adjacent_cue_ranges_without_pcm_drift` 通过，三个相邻区间样本拼接与整轨 PCM 完全相等。 |
| 喜欢、歌单、队列、历史跨重开 | 通过 | Release `cue_track_collections_survive_database_reopen` 通过，并在关闭后重新打开 SQLite 数据库检查四类集合和 CUE playback range。 |
| 非 UTF-8 编码 | 通过 | 解析器严格支持 BOM/UTF-8、GB18030 和 Shift-JIS；歧义时拒绝自动猜测并要求明确编码。既有 CUE Release 筛选已通过。 |

## Release 证据

- 前序验收会话：CUE 筛选 11 项、gapless 筛选 21 项、重开筛选 2 项、队列跨重启 1 项、本地喜欢 1 项均通过。
- 本轮 Release 新编译后的 `lyne-app` 测试目标执行数据库重开验收，通过，807 项单元测试被筛除。
- 同一测试二进制直接执行相邻 CUE PCM 验收，通过，807 项单元测试被筛除。
- 所有手动 Cargo 命令通过 `scripts/cargo.ps1` 执行；测试数据位于 `D:\AI\AudioPlayer` 内。
- 本轮 Release 测试目标编译耗时 7 分 09 秒，依赖缓存复用；未运行 Debug、workspace 全量检查或桌面构建。

## UI 与限制

普通列表/队列/播放器使用既有曲目投影，CUE 编码选择位于库根设置，虚拟分轨隐藏物理标签编辑入口。实现与 SPlayer-Next 源码行为对照结果记录于 [调研](<./splayer-next-research-20261114.md>)。

## 视觉补验

- 已发现本机 SPlayer-Next 1.2.0 安装版，身份记录位于 `tmp/library-batch-20261120/reference1/identity.json`，窗口为 1280x800、96 DPI。
- `tmp/library-batch-20261120/reference1/library.png` 与 `tmp/library-batch-20261120/native3/library-persist-before.png` 显示普通曲库列表的行高、封面、标题/专辑列和播放器栏大体一致。两图曲目数量、排序及页面状态不同，只能作为共用列表投影的样式参考，不能算同输入配对验收。
- 没有取得含 CUE 虚拟分轨行、分段时长和播放范围状态的同输入截图，CUE 专项视觉验收仍未完成。
- 此记录先前称本机没有可运行安装包，该说法不正确，现已更正。功能 PRD 验收结论不因此改变。
