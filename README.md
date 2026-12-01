<div align="center">
  <h1>Sumi</h1>
  <p>Rust 音频引擎驱动的高保真桌面音乐播放器</p>

> 项目正在积极开发中，功能、接口和数据结构仍可能调整。
</div>

## 介绍

Sumi 是一个桌面音乐播放器，桌面界面采用 Rust + GPUI Kit，直接调用同一进程中的应用服务。应用服务复用 audio-engine-core 的解码、DSP 和分析 API，并管理播放、媒体库、队列和账户。HTTP/WebSocket 服务是独立的可选工具。

Tauri/SolidJS 旧应用已于 2026-11-09 移除。当前只维护 GPUI 桌面端，不提供旧版兼容或自动数据迁移；原生界面的未完成功能继续独立开发，删除旧版不代表功能或视觉等价验收已经通过。

项目目标是提供一个本地音乐体验扎实、音频处理链路可控、同时具备在线音乐扩展能力的播放器。当前重点仍在能力补齐、性能边界和 SPlayer 风格体验对齐上。

## 功能状态

| 能力 | 状态 | 说明 |
|------|------|------|
| 本地音频播放 | 可用 | 支持 MP3、FLAC、WAV、AAC、OGG 等常见格式 |
| 高保真处理管道 | 可用 | 64-bit 浮点处理、纯 Rust 重采样、响度测量与 DSP 链路 |
| 本地音乐库 | 可用 | 本地扫描、SQLite 索引、封面缓存、播放历史与队列管理 |
| 网易云音乐 | 部分可用 | 登录、歌单、搜索、云盘/在线播放等能力持续补齐中 |
| QQ / 酷狗目录 | 部分可用 | 搜索、合集详情、分页与匿名歌词已验证；实际播放及依赖音源的下载未通过，账户接入未实施 |
| 歌词显示 | 部分可用 | 本地歌词、在线歌词和高级歌词能力仍在迭代 |
| 频谱/DSP 可视化 | 部分可用 | 频谱分析、动态主题色和全屏播放页持续打磨中 |
| AutoMix | 规划/实验中 | 智能混音、过渡分析和缓存策略仍处于任务规划阶段 |

## 技术栈

| 层级 | 技术 |
|------|------|
| 音频引擎 | Rust, audio-engine-core 2.1, symphonia, cpal, rustfft |
| 桌面框架 | GPUI Kit 0.9.1 |
| 前端 | Rust |
| 渲染 | 原生 GPUI 元素、布局与动画 |
| 数据库 | SQLite, rusqlite |
| 可选服务适配器 | Actix-web, WebSocket |
| 异步运行时 | Tokio |
| 构建 | Cargo, PowerShell |

## 项目结构

```text
Sumi/
├── Cargo.toml / Cargo.lock / rust-toolchain.toml  # 统一工作区与 Rust 1.99.1
├── apps/desktop-gpui/        # GPUI 窗口、展示状态和应用生命周期
├── apps/api-server/       # 独立 HTTP/WebSocket 控制 API 宿主
├── crates/sumi-application/ # 桌面与 API 共用的应用服务、持久化和播放运行时
│   ├── src/application/     # 类型化操作、订阅、任务与退出回收
│   ├── src/player/          # 音频线程、输出和实时回调
│   ├── src/app_database/    # SQLite 数据访问
│   ├── src/app_database/schema.sql # 当前 SQLite schema
│   └── benches/             # 音频、扫描和状态分发基准
├── crates/audio-runtime-paths/  # 数据目录和运行路径
├── crates/windows-runtime-stage/ # PE 依赖检查与运行库分发
├── tools/performance/       # 可选性能采集与对照工具
└── scripts/                 # 构建、校验和维护入口
```

## 开发环境

- Windows 10/11、Visual Studio C++ 构建工具
- PowerShell 7.4+
- rustup：整个工作区固定 Rust 1.99.1，由根目录 rust-toolchain.toml 选择

音频核心固定为 audio-engine-core v2.1.0，默认 rubato feature 使用纯 Rust CoreSinc，无需 SoXR DLL。桌面构建和运行不需要 Node、Python 或 WebView。

## 构建和启动

在仓库根目录执行：

```powershell
# 构建单进程 GPUI 桌面，并检查 Windows 运行库依赖
pwsh -NoProfile -File scripts/build-desktop.ps1

# 手动 Cargo 命令统一使用共享的项目内 Cargo home 和 target
pwsh -NoProfile -File scripts/cargo.ps1 test --workspace --locked

# 启动原生桌面；音频运行时嵌入同一进程
pwsh -NoProfile -File apps/desktop-gpui/scripts/run.ps1
```

默认产物为 target/release/sumi-desktop-gpui.exe。脚本支持仓库内的 CARGO_TARGET_DIR；启动脚本支持 -Binary、-DataDir 显式路径。可选服务使用 `pwsh -NoProfile -File scripts/cargo.ps1 build --release --locked -p sumi-api-server` 单独构建，产物名为 audio_server.exe。当前提供原生可执行文件和启动脚本，安装器尚未完成。

默认数据目录为 `%LOCALAPPDATA%/Sumi/GPUI`。`SUMI_DATA_DIR` 可以覆盖该路径。更详细的运行与功能边界见 [原生桌面说明](apps/desktop-gpui/README.md)。

## 验证

```powershell
# GPUI 格式、单元测试、严格 Clippy、release 构建与运行库检查
pwsh -NoProfile -File scripts/build-desktop.ps1 -Check

# 整个工作区
pwsh -NoProfile -File scripts/cargo.ps1 test --workspace --locked

# 独立临时数据与静音音频的嵌入式集成测试（需要实际输出设备）
cmd /c apps\desktop-gpui\scripts\build.cmd integration

# 可选性能工具验证，先按工具说明安装 Python 依赖
pwsh -NoProfile -File tools/performance/run.ps1 validate
```

性能工具验证依赖 Python 3.11+、Node 24 和 Ruff 0.14.4。工具的职责边界、依赖安装和采集命令见 [性能工具说明](tools/performance/README.md)。Electron 只用于可选对照基准。
普通测试、Loom、外部夹具、设备与性能验收的分类入口见 [测试运行说明](docs/testing.md)。

## 架构特点

### 音频引擎

- 模块化 DSP 处理管道
- 多格式解码与 gapless playback
- 响度测量、限制器、交叉馈送和重采样链路
- 面向实时音频线程的低分配、低阻塞设计
- 性能基准覆盖播放、扫描、WebSocket 和 DSP 热路径

### 应用服务

- 类型化 Rust 服务供桌面直接调用；有界任务和独立播放控制队列
- 版本化状态订阅和类型化事件驱动刷新；可选服务负责 HTTP/WS 编码
- SQLite 持久化媒体库、播放历史、封面缓存和网易云账户摘要
- 网易云音乐 API 代理与领域化客户端接口

### 桌面前端

- GPUI 实体状态、类型化路由和虚拟列表
- 原生窗口拥有嵌入式应用运行时，后台初始化并在退出时回收所有自有工作线程
- SPlayer 风格的页面、设置、播放器和媒体列表体验
- 原生组件、后台任务和有界图片缓存

## 性能方向

- `target-cpu=native` 可用于本地优化构建
- 音频参数更新尽量使用 atomic/lock-free 模式
- 音频回调路径避免阻塞操作和不必要分配
- 本地扫描使用批量写入、文件封面引用和受控内存批次
- 关键路径通过 `crates/sumi-bench/benches/` 下的基准测试持续约束

### 当前原生基线（2026-11-12）

原生 GPUI 应用的 CPU/RSS、PresentMon 帧指标、真实歌曲播放内存与播放响应，已冻结在 [Native Baseline 2026-11-12](docs/performance/native-baseline-20261112.md)。该轮的曲库位于移动云盘挂载卷，扫描耗时与下方本地磁盘口径不可直接比较。

### 真实曲库基准

在一组 594 个文件、约 23.14 GB 的真实本地曲库 warm-cache 基准中，Sumi 默认 2-worker 扫描用时约 1.18 秒，索引 593 个条目，峰值 RSS 约 33 MB。作为对照，SPlayer native scanner baseline 本轮用时约 2.18 秒，索引 590 个条目，峰值 RSS 约 93 MB。

这些数字只代表该语料与该环境，不等同于所有磁盘、冷缓存、WebDAV 或异常标签文件的通用结论。完整命令、数据和限制见 [Real Library Benchmark](docs/performance/real-library-benchmark.md)。

### 真实播放响应基准

在同一首本地 96 kHz FLAC 的 warm-cache 播放基准中，Sumi streaming-first-buffer 的 light-DSP 配置首播 p50 约 1.2 ms、窗口内后退 seek 合计 p50 约 15.7 ms、queue next-track 到播放推进约 14.3 ms；同口径 WebAudio light-DSP 对照分别约 30.4 ms、32.4 ms、388.1 ms。WebAudio 在 resume 和普通 seek convergence 上仍更快。

这些结果用于约束播放响应和资源占用，不等同于完整音质体验证明。额外的 44.1 kHz FLAC、MP3、120 MB 级 FLAC 矩阵、30 分钟 native 稳定性样本、callback/DSP/resampler 实时预算证据，以及 THD+N、频响、限幅、重采样 stopband、dither/noise-shaping 频谱、公开 EBU 响度/true-peak 参考语料和全输出链 intersample true-peak 的离线客观质量测量，见 [Playback Latency Benchmark](docs/performance/playback-latency-benchmark.md)。

当前离线音质证据显示：EBU Tech 3341/3342 响度参考 55/55 通过，EBU true-peak 参考 9/9 通过；但全输出链 true-peak 压限仍暴露边界，压力样本最坏到 +1.977 dBTP，说明现有 `PeakLimiter` 是 sample-peak/lookahead 限制器，不是已证明的 oversampled true-peak limiter。

## 致谢

- [SPlayer](https://github.com/imsyy/SPlayer) - 前端体验与交互参考
- [NeteaseCloudMusicApi](https://github.com/neteasecloudmusicapienhanced/api-enhanced) - 网易云音乐 API 参考
- [applemusic-like-lyrics](https://github.com/Steve-xmh/applemusic-like-lyrics) - Apple Music 风格歌词显示

## 贡献

欢迎提交 issue 和 pull request。建议在提交前至少运行与改动相关的检查：

- Rust：通过 `scripts/cargo.ps1` 运行 `fmt`、`check --workspace --all-targets` 和相关 `test`
- GPUI：`cmd /c apps\desktop-gpui\scripts\build.cmd check`
- 提交信息：建议遵循 [Conventional Commits](https://www.conventionalcommits.org/)

## 常见问题

### Windows bench / 运行时提示找不到 DLL

默认重采样后端不依赖 `libsoxr.dll`。桌面构建会在链接完成后扫描实际 PE 导入，检查并复制所需的非系统 DLL；无需预先准备固定的 SoXR DLL 集。

也可以对具体产物手动运行检查：

```powershell
.\scripts\stage-windows-runtime.ps1 -Profile release -Root .\target\release\audio_server.exe
```

跑 release bench 时建议用包装脚本（验证实际运行库依赖，使用统一 release profile）：

默认产物写入 `target/benchmarks`（或仓库内 `$env:CARGO_TARGET_DIR/benchmarks`），避免基准附带构建覆盖正式服务。使用 `-TargetDir` 时也应指定仓库内独立的基准目录。

```powershell
.\scripts\run-release-bench.ps1 -Bench source_seek_perf --quick
.\scripts\run-release-bench.ps1 -Bench audio_callback_output_path_perf --quick
.\scripts\run-release-bench.ps1 -Bench pcm_window_perf --quick
```

### 音频播放卡顿

可以尝试使用本机 CPU 优化构建：

```powershell
$env:RUSTFLAGS = "-C target-cpu=native"
pwsh -NoProfile -File scripts/cargo.ps1 build --release -p sumi-desktop-gpui
```

### 可选 HTTP 服务的 AVX2 / AVX-512 构建

此入口只构建可选服务，不构建或启动 GPUI 桌面。桌面继续使用 [build-desktop.ps1](scripts/build-desktop.ps1)。

```powershell
.\scripts\build_all.ps1

# 可覆盖构建缓存和导出目录；相对路径以主 checkout 根目录为基准
.\scripts\build_all.ps1 -TargetDir target/server-variants -OutputDir output/audio_engine

# 隔离的脚本回归，不编译、不启动播放器
pwsh -NoProfile -File scripts/tests/build_all.tests.ps1
```

默认构建缓存为 `target/server-variants`（设置仓库内的 `CARGO_TARGET_DIR` 时使用该目录），两种 CPU 分别使用独立子目录。导出目录默认为 `output/audio_engine`，保留 `audio_server.exe` / `audio_server_avx512.exe` 文件名；导出前验证并附带实际需要的 Windows 运行库，不移动 Cargo 原产物。`scripts/cargo.ps1` 为手动 Cargo 命令设置主 checkout 共享的 Cargo home、target 和临时目录。不同 worktree 的 Cargo 构建会串行使用共享 target 锁，完成后可复用已有依赖产物。

额外编译选项使用 `CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS`；若存在优先级更高的 `RUSTFLAGS` / `CARGO_ENCODED_RUSTFLAGS`，脚本直接拒绝，避免静默生成错误 CPU 版本。成功和失败都会恢复调用者的环境变量与工作目录。

## 免责声明

Sumi 的网易云音乐相关能力依赖第三方接口或协议行为，仅供个人学习、研究和互操作性探索。使用者需要自行确认所在地区、平台协议和使用场景的合法性，不得将本项目用于违法、侵权、绕过平台限制或损害第三方权益的用途。

本项目按现状提供，不对可用性、稳定性、数据准确性或第三方服务可访问性作出保证。因使用本项目产生的账号、数据、版权、服务条款或其他风险，由使用者自行承担。

## 开源许可

本项目基于 [GNU Affero General Public License v3.0](https://www.gnu.org/licenses/agpl-3.0.html) 开源。修改、分发、部署网络服务或派生项目时，请遵守 AGPL-3.0 的源代码提供、许可证保留和版权声明要求。

详情请阅读 [LICENSE](LICENSE)。
