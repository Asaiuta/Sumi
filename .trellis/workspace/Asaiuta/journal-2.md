# Journal - Asaiuta (Part 2)

> Continuation from `journal-1.md` (archived at ~2000 lines)
> Started: 2026-11-25

---



## Session 49: 本地歌词 P0 收口与多平台前置设计
<!-- trellis-session: v=3 fp=da2e9b22f6e42bd8 -->

**Date**: 2026-11-25
**Task**: 本地歌词 P0 收口与多平台前置设计
**Branch**: `master`

### Summary

避开正在进行的变速变调工作，在独立工作树复验本地歌词 P0；按安装版 SPlayer-Next 1.2.0 修正局部 UI 并完成两主题运行。QQ/酷狗仅完成前置设计与源码核查，下一切片为离线目录契约。
Topics: [.trellis/research/11-21-local-lyric-library.md](../../research/11-21-local-lyric-library.md), [.trellis/research/11-12-multi-provider-search.md](../../research/11-12-multi-provider-search.md)

### Main Changes

- 本轮两个精确文件批次已提交；并行播放器改动与共享 journal 其他内容未暂存，未推送。

### Git Commits

| Hash | Message |
|------|---------|
| `d3416b0` | test(native): stabilize local lyric acceptance fixtures |

### Testing

- 桌面 248 passed/7 ignored，集成 2 passed，当前后端歌词 32 passed；default/probe 构建和严格 Clippy 通过；候选 Light/Dark 各18阶段、8快照、2次正常退出。
- 安装版参考实际窗口1200x1000/96DPI，正常态Add底色最多一个RGB等级差，删除图标偏移消除；普通发行版隔离运行因系统托盘初始化未验收。

### Next Steps

- QQ/酷狗 S1 可独立实现平台/集合身份、查询游标与离线解析；真实接口、账户、播放及其 UI 门仍待验证。


## Session 50: 变速输出暂存移除与 worker 性能复测
<!-- trellis-session: v=3 fp=120b74c2b8f400fd -->

**Date**: 2026-11-25
**Task**: 变速输出暂存移除与 worker 性能复测
**Branch**: `master`

### Summary

候选 planar f32 输出直接交错写入 worker 目标块，移除候选私有 f64 暂存和后续整段复制。候选 81 格通过。worker 81 格无缺帧和 callback 分配，但有一个 96 kHz 短周期超限，保留为失败证据。父级播放接入仍未完成。
Topics: [.trellis/research/11-12-speed-pitch-time-stretch/design.md](../../research/11-12-speed-pitch-time-stretch/design.md), [.trellis/research/11-12-speed-pitch-time-stretch/research/rust-production-kernel-20261125/report.md](../../research/11-12-speed-pitch-time-stretch/research/rust-production-kernel-20261125/report.md)

### Main Changes

- 候选输出按帧范围直接转换到 caller 提供的 interleaved f64 worker block，移除一份 O(frames × channels) 暂存和一次完整复制。
- 修正 worker allocation gate，区分 gross TLS teardown 事件与 callback steady-state 分配。

### Git Commits

(No associated commits)

### Testing

- Release stretch_candidate 5/5，stretch_delivery 10/10。
- Release candidate 81 格 exit 0。
- 生产 worker 81 格完成，0 缺帧，0 callback alloc/free，1 个 period exceed，exit 1。
- sumi-app Clippy、格式和 diff 检查通过。

### Next Steps

- 继续实现前按 integration-boundaries.md 处理 PCM-window 读取、seek/换曲身份、旁路重叠、平滑参数更新和生产回调接入门禁。


## Session 51: 变速窗口输入适配与 seek 槽争用修复
<!-- trellis-session: v=3 fp=d715c71c1a4ee363 -->

**Date**: 2026-11-26
**Task**: 变速窗口输入适配与 seek 槽争用修复
**Branch**: `master`

### Summary

续接变速 P1 的驻留 PCM 输入边界：复用现有窗口拷贝，拒绝失效身份，修复暂停 seek 遇到短暂读槽争用时被永久记为失败的问题。生产变速播放仍未接入。
Topics: [.trellis/research/11-12-speed-pitch-time-stretch.md](../../research/11-12-speed-pitch-time-stretch.md), [.trellis/research/11-12-speed-pitch-time-stretch/research/window-source-20261126.md](../../research/11-12-speed-pitch-time-stretch/research/window-source-20261126.md)

### Main Changes

- 保留既有 callback 源区间改动；与并行 catalog 工作隔离验证，7/7 源码哈希匹配。

### Git Commits

(No associated commits)

### Testing

- 旧 seek 回归 exit 101；修复后应用库 824 passed/5 ignored，Release 内核 5/5、交付 12/12，严格 all-target Clippy 与格式通过。
- 跨槽输入 64/256/1024 帧均零分配；p50 为 100/100/200 ns。回调输出与重采样 --check 通过，不代表性能预算门通过。

### Next Steps

- 继续生产 worker owner、窗口容量/预读准入、回调消费及参数/旁路/seek/换曲交接；保留原 81-cell 周期失败证据。


## Session 52: 变速变调真实音乐两端试听确认及 AB 欠载跟进
<!-- trellis-session: v=3 fp=504cbeb6cb5f9a4a -->

**Date**: 2026-11-26
**Task**: 变速变调真实音乐两端试听确认及 AB 欠载跟进
**Branch**: `master`

### Summary

用户提供 Nightglow 音乐，明确接受 0.5x 和 2x 片段音质。生产接入已实现，原生稳态通过；AB 回跳欠载仍在修复，不能标任务完成。
Topics: [.trellis/research/11-12-speed-pitch-time-stretch/research/production-20261126.md](../../research/11-12-speed-pitch-time-stretch/research/production-20261126.md)

### Git Commits

(No associated commits)

### Testing

- Clippy exit0; app 830 passed/1 failed/5 ignored with same-binary failed-test recheck pass; desktop 253/7; candidate 5 and delivery 13 release pass

### Next Steps

- 完成 retained-A 预热回归与实际设备复验、90格矩阵及最终源码/二进制身份闭环


## Session 53: 多平台搜索 S3 接入与验收跟进
<!-- trellis-session: v=3 fp=ef6f9a329eec0e37 -->

**Date**: 2026-11-26
**Task**: 多平台搜索 S3 接入与验收跟进
**Branch**: `master`

### Summary

用户要求代码完成后持续验收至闭环，并复用本地 GPUI visual probe。接入 NCM/QM/KG 搜索页与 Provider 路由，修复旧建议状态串平台和 NCM 关系 ID 丢失。cargo check、Scoped rustfmt、locale 与 probe 脚本测试通过。GPUI 单测因 D: 空间不足失败，当前源码探针截图待重建，父任务保持开放。
Topics: [.trellis/research/11-12-multi-provider-search/research/catalog-s3-search-ui-implementation-20261126.md](../../research/11-12-multi-provider-search/research/catalog-s3-search-ui-implementation-20261126.md)

### Main Changes

- 搜索页使用 CatalogService continuation；搜索路由包含 Provider、类别和关键词；不可用的 QQ/KG 播放/详情明确提示。
- 切换 Provider 时使 NCM 建议请求失效，保留有效歌手/专辑身份；新增 Provider 历史返回与元数据适配单测。

### Git Commits

(No associated commits)

### Testing

- cargo check -p sumi-desktop-gpui --features native-probe exit 0；scoped rustfmt、diff、locale 检查通过。
- cargo test -p sumi-desktop-gpui --features native-probe 因 D: 空间不足退出，未执行测试。

### Next Steps

- 释放 D: 空间后重跑单线程 GPUI 与 catalog 测试、Clippy；构建当前 native-probe 并完成 1280x800 SPlayer 对照与切换交互验收。


## Session 54: 变速变调实机问题修复与共享target核验
<!-- trellis-session: v=3 fp=5094e5e344a81243 -->

**Date**: 2026-11-26
**Task**: 变速变调实机问题修复与共享target核验
**Branch**: `master`

### Summary

用户接受Nightglow两端；AB连续回跳通过，修正冷启动超时、播放中源seek预热和共享回退身份；834项应用回归通过，最终Release门禁继续。实查未使用独立target。
Topics: [.trellis/research/11-12-speed-pitch-time-stretch/research/production-20261126.md](../../research/11-12-speed-pitch-time-stretch/research/production-20261126.md)

### Git Commits

(No associated commits)

### Testing

- app834/0/5; player286/0/1; candidate5; delivery13; Clippy exit0; prior90-row matrix86run+4startup failures retained

### Next Steps

- 收取release-final-06并冻结；无编译时matrix_run.py；新native设备/功能/同profile重启；桌面测试、主树身份、文档与coverage收尾。


## Session 55: 多平台搜索 S3 本地验收收口
<!-- trellis-session: v=3 fp=056f9271e64f2866 -->

**Date**: 2026-11-26
**Task**: 多平台搜索 S3 本地验收收口
**Branch**: `master`

### Summary

按用户要求继续至验收闭环并复用仓库 native-probe。GPUI 全量测试 255 passed、7 ignored；probe 对 12 个唯一平台/类别组合和搜索历史交互通过路由验证，33 项源文件哈希全匹配。对照 1.2.0 参考确认选择器与分类栏位置，记录网络阻断造成的成功态验收边界。S3 搜索 UI 本地验收通过，父任务仍因只读详情、真实响应、账户和播放交接保持开放。
Topics: [.trellis/research/11-12-multi-provider-search/research/catalog-s3-search-ui-implementation-20261126.md](../../research/11-12-multi-provider-search/research/catalog-s3-search-ui-implementation-20261126.md)

### Main Changes

- 记录 selector 是搜索页局部 GPUI 渲染函数，不是新增共享组件类型。

### Git Commits

(No associated commits)

### Testing

- native-probe：13 个场景记录、12 个唯一平台/类别组合、18 个交互步骤，1280x800/96 DPI/每场景 3 稳定帧，应用 exit 0。

### Next Steps

- 多平台父任务后续继续只读详情、真实 provider 样本、账户及播放/歌词/下载交接。


## Session 56: 多平台搜索真实响应与续页复验
<!-- trellis-session: v=3 fp=59c635358db3325f -->

**Date**: 2026-11-26
**Task**: 多平台搜索真实响应与续页复验
**Branch**: `master`

### Summary

在生产搜索页完成匿名 NCM / QQ / 酷狗四类结果矩阵复验，修正 QQ 专辑 30 项页大小，并修复合集分页截图滚动行数。QQ 歌手在 30 项请求下仍返回 provider 业务码 2001，父任务维持开放。
Topics: [.trellis/research/11-12-multi-provider-search/research/catalog-s3-search-ui-implementation-20261126.md](../../research/11-12-multi-provider-search/research/catalog-s3-search-ui-implementation-20261126.md)

### Main Changes

- QQ album page size is capped at the live-accepted 30 items and continuation remains query-bound.
- Collection probe scrolling now uses the same grid column calculation as the production search view.
- Research status and search-route coverage now record live matrix results and remaining gates.

### Git Commits

(No associated commits)

### Testing

- sumi-app catalog tests: 23 passed.
- sumi-desktop-gpui native-probe tests: 256 passed, 7 ignored.
- native-probe release build and QQ album live search/pagination: exit 0, 30 to 60 entries, all with artwork.
- native visual probe tests: 6 passed. rustfmt and git diff --check passed.

### Next Steps

- Investigate QQ artist business error 2001 using provider contract evidence, then complete category-matched reference visuals and read-only QQ/Kugou detail acceptance.


## Session 57: QQ 歌手 query-specific 真实响应复核
<!-- trellis-session: v=3 fp=fac6bdaad2e4a3ef -->

**Date**: 2026-11-26
**Task**: QQ 歌手 query-specific 真实响应复核
**Branch**: `master`

### Summary

使用隔离匿名数据目录和生产搜索页面查询“陈奕迅”，QQ 歌手返回 10 项且 10 项都有封面，结果身份匹配，应用 exit 0。此前“周杰伦”歌手查询的 inner=2001 是 query-specific provider 响应。
Topics: [.trellis/research/11-12-multi-provider-search/research/catalog-s3-search-ui-implementation-20261126.md](../../research/11-12-multi-provider-search/research/catalog-s3-search-ui-implementation-20261126.md)

### Main Changes

- Added an anonymous QQ artist control query and retained its screenshot and manifest under multi-provider-live-20261126-12.
- Recorded card-level reference geometry for album and artist covers.

### Git Commits

(No associated commits)

### Testing

- Production QQ artist search for 陈奕迅: 10 matching entries, 10 artworks, 3 stable frames, exit 0.

### Next Steps

- Continue with full paired album/artist/playlist search references and QQ/KG read-only detail acceptance.


## Session 58: 多平台实时搜索标签与视觉复验
<!-- trellis-session: v=3 fp=b19f3a4fa64d8c64 -->

**Date**: 2026-11-27
**Task**: 多平台实时搜索标签与视觉复验
**Branch**: `master`

### Summary

复用现有 CatalogService、TrackRow 与 native-probe 完成 QQ/酷狗匿名歌曲分页和行视觉验收；补齐依据 provider 文件大小/有效变体 hash 的音质标签映射，并记录已确认的实现复用、性能对比与 UI 对照验收规则。多平台检索父任务保持 in_progress，详情、账户和播放交接仍开放。
Topics: [.trellis/spec/backend/quality-guidelines.md](../../spec/backend/quality-guidelines.md), [.trellis/research/11-12-multi-provider-search/research/catalog-s3-search-ui-implementation-20261126.md](../../research/11-12-multi-provider-search/research/catalog-s3-search-ui-implementation-20261126.md)

### Main Changes

- QQ/Kugou 标签通过现有结果行展示，未新增 UI 组件。

### Git Commits

(No associated commits)

### Testing

- 目录解析器 11 passed；GPUI 256 passed / 7 ignored；release native-probe 构建和实时探针 exit 0。

### Next Steps

- 后续继续处理 QQ/Kugou 只读详情、账户与播放交接，避免重做已验收搜索路径。


## Session 59: QQ/酷狗歌手统计与详情视觉复验
<!-- trellis-session: v=3 fp=953b64e50b5a5878 -->

**Date**: 2026-11-27
**Task**: QQ/酷狗歌手统计与详情视觉复验
**Branch**: `master`

### Summary

修正 QQ/酷狗歌手专辑总数在详情页显示为零或已加载页数的问题。真实账户外详情矩阵、歌曲/专辑标签统计、封面加载和安装版参考层级完成复验。匿名 provider 仍未提供可播放音源，播放和依赖音源的下载未验收，账户切片按用户指示排除。
Topics: [.trellis/research/11-12-multi-provider-search/research/catalog-s4-detail-playback-20261127.md](../../research/11-12-multi-provider-search/research/catalog-s4-detail-playback-20261127.md), [.trellis/spec/backend/quality-guidelines.md](../../spec/backend/quality-guidelines.md)

### Main Changes

- CatalogCollection 保留 QQ/KG 搜索返回的专辑总数，分页响应保留总量并更新当前路由；未知总量不显示为零。
- 按安装版 SPlayer-Next 参考核对歌手头部统计、标签、合集封面和歌曲列表层级。

### Git Commits

(No associated commits)

### Testing

- 目录定向测试 38 passed；GPUI native-probe 测试 262 passed、7 ignored；release 构建、格式检查、git diff --check 通过。
- 真实 QQ/KG 详情矩阵 8/8 完成，14 张 1280×800 截图稳定帧与哈希校验通过，应用 exit 0。

### Next Steps

- 若要闭合播放/下载，等待 provider 提供匿名可用音源或另行授权账户范围；当前任务父项保持开放。


## Session 60: QQ 歌手专辑封面真实补缺验收
<!-- trellis-session: v=3 fp=bed507f33d55218e -->

**Date**: 2026-11-27
**Task**: QQ 歌手专辑封面真实补缺验收
**Branch**: `master`

### Summary

定位并修复 QQ 歌手专辑列表真实响应缺少封面 URL 的问题，从 album MID 使用现有 QQ 封面 URL 规则补全。真实 QQ/酷狗详情矩阵、两家专辑卡片点击路由与页面、封面滚动续页均复验；配对采样记录资源差异，PresentMon 因 ETW 权限不可用，未取得帧时数据。目录测试 39 passed，GPUI native-probe 262 passed/7 ignored，应用正常退出。账户范围仍排除，匿名播放/下载音源仍未闭环。
Topics: [.trellis/research/11-12-multi-provider-search/research/catalog-s4-detail-playback-20261127.md](../../research/11-12-multi-provider-search/research/catalog-s4-detail-playback-20261127.md)

### Main Changes

- 修复并真实验收 QQ 歌手专辑卡片封面，复用既有 GPUI 卡片组件

### Git Commits

(No associated commits)

### Testing

- sumi-app catalog 39 passed；GPUI native-probe 262 passed / 7 ignored；8 个真实详情场景、16 张截图、两个 album card route 和三组干净性能采样

### Next Steps

- QQ/KG 匿名流地址仍缺失，账户范围排除时实际播放与依赖音源的下载尚无法验收；PresentMon ETW 呈现帧时间待具备权限后补测


## Session 61: 变速变调最终复验：回调通过，独占推进门未过
<!-- trellis-session: v=3 fp=5b29e42adf208fec -->

**Date**: 2026-11-27
**Task**: 变速变调最终复验：回调通过，独占推进门未过
**Branch**: `master`

### Summary

当前源码Release、880项应用和262项桌面回归、严格Clippy通过。合格主机条件下生产回调90/90全零错误；设备36格中31通过，5格真实独占推进偏慢，1x对照也复现。AB/seek/切歌/速度UI及同profile重启复位通过范围内验证，任务保留in_progress。
Topics: [.trellis/research/11-12-speed-pitch-time-stretch.md](../../research/11-12-speed-pitch-time-stretch.md), [.trellis/research/11-12-speed-pitch-time-stretch/research/acceptance-20261127/README.md](../../research/11-12-speed-pitch-time-stretch/research/acceptance-20261127/README.md)

### Main Changes

- 更新主题、父项、路线图、需求回调门和coverage；保存49份哈希证据。无产品源码修改。

### Git Commits

(No associated commits)

### Testing

- app880/0/5；desktop262/0/7；Clippy/Release/locales exit0；callback90/90，38610次零超期/欠载/分配；设备31/36；两个完整原生运行正常退出。

### Next Steps

- 定位WASAPI真实独占的墙钟推进偏慢，先复核设备/调度与1x对照，再按原36格设备门复验；不重做已通过的共享输出和回调实现。


## Session 62: 变速变调独占推进修复与最终验收通过
<!-- trellis-session: v=3 fp=b5223e3bf6b3941f -->

**Date**: 2026-11-27
**Task**: 变速变调独占推进修复与最终验收通过
**Branch**: `master`

### Summary

修复本机Realtek独占输出启动与seek后推进偏慢，原门槛下冻结范围最终验收全部通过，变速变调主题与元数据已同步completed；历史失败与验证边界保留。
Topics: [.trellis/research/11-12-speed-pitch-time-stretch.md](../../research/11-12-speed-pitch-time-stretch.md)

### Main Changes

- ExclusiveEndpoint统一管理设备生命周期：先分配和预填再启动；seek重开相同协商格式，暂停seek不消费PCM，普通暂停与自然预载保持原流。
- 同步PRD、实施清单、设计、父主题、路线图、coverage及播放发布规范；最终报告归档95份证据并核对SHA-256。

### Git Commits

(No associated commits)

### Testing

- 1160项测试通过；Release/native-probe、严格Clippy、格式、本地化exit0；硬件45/45、合格设备36/36、独占对照6/6，沿用源码身份匹配的callback90/90。
- AB/seek、手动换曲、自然预载、UI/歌词与同profile重启复位通过；最终设备711次主机采样合格，含切换零欠载/DSP/mismatch，正常退出0，无遗留后代。

### Next Steps

- 本任务已结项；更广听感、完整DPI/主题/物理输入和远程CI保留原验证边界，后续按现行路线图推进。
