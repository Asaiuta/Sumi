<div align="center">
  <img alt="Sumi" width="96" src="apps/desktop-gpui/assets/icons/sumi.svg" />
  <h1>Sumi</h1>
  <p><strong>原生轻量，兼得现代视觉与高保真音频引擎的桌面音乐播放器</strong></p>
  <p>
    <img alt="Platform" src="https://img.shields.io/badge/Platform-Windows%2010%2F11-0078D4?style=flat-square" />
    <img alt="Built with" src="https://img.shields.io/badge/Built%20with-Rust%20%2B%20GPUI-DEA584?style=flat-square" />
    <img alt="Status" src="https://img.shields.io/badge/Status-%E5%BC%80%E5%8F%91%E9%A2%84%E8%A7%88%E4%B8%AD-orange?style=flat-square" />
    <img alt="License" src="https://img.shields.io/badge/License-AGPL--3.0-blue?style=flat-square" />
  </p>
</div>

<p align="center">简体中文 · <a href="README.en.md">English</a></p>

> **当前为预览版**：Windows 安装包直接在 [Releases](https://github.com/Asaiuta/Sumi/releases) 页下载。
>
> **项目使用意愿**：开发者希望本项目用于个人学习与研究，不希望用于商业目的。此为项目意愿说明，不构成对 AGPL-3.0 授权权利的额外限制。许可条件以 [AGPL-3.0](LICENSE) 为准，详见[用户协议与免责声明](docs/user-agreement.md)。

[查看更新日志](CHANGELOG.md)

## 界面预览

| 本地音乐库（浅色模式） | 全屏播放页（经典布局） |
| :---: | :---: |
| ![Sumi 本地音乐库](docs/images/library-light.png) | ![Sumi 全屏播放页经典布局](docs/images/player-classic.png) |

<details>
<summary>查看更多界面截图（首页 / Apple Music 风格播放页 / 深色模式与英文界面 / 设置中心）</summary>

| 首页与快捷入口 | 全屏播放页（Apple Music 风格） |
| :---: | :---: |
| ![Sumi 首页](docs/images/home-light.png) | ![Sumi Apple Music 风格播放页](docs/images/player-apple.png) |

| 深色模式与英文界面 | 外观与模块化设置中心 |
| :---: | :---: |
| ![Sumi 深色模式与英文界面](docs/images/library-dark-en.png) | ![Sumi 深色设置界面](docs/images/settings-dark.png) |

</details>

## 为什么是 Sumi？

现代好看的播放器大多跑在 Electron / WebView 里，界面顺滑但常驻内存偏高；传统轻量原生播放器省资源，界面和交互却停在十几年前。

Sumi 用 **Rust + GPUI** 从零重写：界面和过渡动画全部由 GPU 原生绘制，没有浏览器内核；长音频边解码边播，不会把整首歌一次性读进内存。

### 资源占用（同机实测）

同一台机器、同一个 1280×800 前台窗口、同一首 51.3 MiB 本地 FLAC、同样 592 首曲库，静置后 60 s 采样取中位数（两轮区间）。内存主指标用**专用工作集**——就是任务管理器「内存」列显示的那个数；RSS 含系统共享页，只作参考：

| 场景 | Sumi | SPlayer-Next 1.2.1（Electron） | 倍数 |
| --- | ---: | ---: | ---: |
| 空闲 · 专用工作集 | 32–33 MiB | 217–220 MiB | 6.5× |
| 播放中 · 专用工作集 | 47–53 MiB | 229 MiB | 4.3–4.9× |
| 空闲 / 播放中 · RSS（参考） | 94 / 118–129 MiB | 528–533 / 541–545 MiB | — |
| 播放中 · CPU（单核 %） | 6 % | 28–36 % | 4.6–6× |
| 进程 / 线程 / 句柄 | 1 / 59–77 / 650–870 | 4 / 210–214 / 2750+ | — |
| 冷启动到画面稳定 | 1.2–2.0 s | 2.1–3.3 s | — |
| 播放中 · GPU 专用显存 | 30 MiB | 36 MiB | — |

口径：i5-12500H / 15.68 GiB / 2560×1440 @ 96 DPI；

## 核心亮点

- **发烧级输出链路** —— 原生解码 FLAC / APE / WV 等无损格式，支持 CUE 整轨分轨；独占输出绕开系统混音器，直接交给声卡。
- **调音工具齐全** —— 10 段均衡器（IIR / FIR）、音量均衡、下一曲无缝预载，采样率与位深随时可见。
- **播放控制不止播放** —— 变速变调、A-B 区间循环、定时关闭，以及听歌识曲。
- **四种全屏播放页** —— 经典、全屏封面、全屏歌词、Apple Music 风格，配封面取色与实时频谱。
- **逐字歌词，能放到桌面上** —— 逐字高亮、翻译与音译、弹簧滚动动画；桌面歌词悬浮置顶，中 / 日 / 韩 / 英分语种字体。
- **曲库自己管** —— 添加目录即自动扫描并监听变化，批量改标签与封面，按艺人 / 专辑 / 文件夹浏览，附聆听足迹统计。
- **融入 Windows** —— 系统媒体控制、任务栏播放进度、全局快捷键、深浅色与中英实时切换、配置备份恢复。

<details>
<summary>展开完整能力清单（含在线音乐与 AI 控制）</summary>

### 音频引擎与工具箱

- 支持 FLAC、MP3、WAV、AAC、M4A、OGG、Opus、ALAC、APE、WV、AIFF 等常见无损与有损格式，并支持本地 **CUE 整轨分轨**（自动识别 UTF-8 / GB18030 / Shift-JIS 编码）。
- **Windows WASAPI 独占模式**：绕过系统混音器，避免系统音量、音效与重采样介入输出。
- 64-bit 浮点 DSP 链路、**IIR / FIR 10 段均衡器**（含前级与预设）、音量均衡（响度标准化）、下一曲无缝预载，可随时查看当前采样率、位深与输出设备状态。
- **变速变调**（0.5x–2.0x 速率与 ±12 半音独立调节，支持音调同步）、**A-B 区间循环**、**定时关闭**（支持「播完当前歌曲再停」）、**听歌识曲**（系统内录或麦克风）。

### 播放页与歌词

- **四种全屏布局** —— 经典、全屏封面、全屏歌词、Apple Music 风格，搭配封面模糊背景、自动沉浸模式与实时音乐频谱。
- 点击全屏页的歌词格式标签（如 TTML 或 NO-LRC），可调整在线歌词来源偏好，与歌词设置同步。
- 逐字高亮、翻译与逐行音译、可调物理参数的弹簧滚动动画、时间偏移微调、制作信息排除规则；可添加**本地歌词库**目录（优先匹配 TTML / LRC）。
- **独立桌面歌词、灵动岛与任务栏歌词** —— 桌面歌词悬浮置顶、一键锁定、双行显示、逐字高亮、描边与半透明背景遮罩，中 / 日 / 韩 / 英分语种字体配置；同时支持灵动岛与任务栏歌词显示。

### 曲库、标签与统计

- 添加音乐目录即自动扫描并监听文件变化；按歌曲、艺人、专辑、文件夹树浏览与多碟分组，支持拼音与自然数字排序、页内筛选、批量操作、歌单 / 队列 / 播放历史。
- **网络媒体源** —— 可添加 WebDAV 目录作为曲库来源，也支持在「媒体来源」设置中配置并测试 Subsonic / Navidrome / Jellyfin / Emby 媒体服务器，保存前可先测试连接。
- **内置元数据编辑器** —— 单曲及批量（最多 200 首）修改标题、艺人、专辑、封面与内嵌歌词，支持联网匹配标签与封面。
- 近 90 天听歌热力图、偏好播放时段分布、无损曲目占比、最常听的歌曲 / 专辑 / 歌手排行。

### 桌面集成

- 浅色 / 深色 / 跟随系统 / 封面取色主题、自定义窗口壁纸、自定义侧边栏、中英双语实时切换、全局快捷键、HTTP / HTTPS / SOCKS5 网络代理、精细化本地缓存管理，以及 v3 便携配置备份与恢复。
- **Last.fm 集成** —— 支持账号授权、正在播放、Scrobble 与红心同步（真实账号实机验收仍需配置 API 凭据）。
- 支持 Windows 系统媒体控制（SMTC）、任务栏播放进度和缩略图控制。任务栏与 Alt+Tab 使用系统窗口预览，不再单独显示专辑封面。
- **本地 AI 控播（MCP）** —— 默认关闭，支持为主流 AI 客户端生成配置。可搜索本地曲库、读取曲目详情，按意图选择替换队列并播放、追加或安排下一首。只读 Resources 提供播放状态、队列、歌词、封面、曲库与本地歌单概览。连接密钥加密保存。
- **VCP 生态** —— 在「设置 → AI 集成 → VCP」启用 Sumi 音乐节点，为 VCPToolBox Agent 提供本地曲库搜索、队列和控播能力。替换整条队列需单独授权。[配置与命令](docs/vcp-integration-design.md)

### 在线音乐（持续完善）

- 网易云音乐账号登录（扫码或官方网页登录）、每日推荐（含历史归档）、私人 FM、心动模式、云盘管理、歌曲热评，以及可内嵌封面 / 标签 / 歌词的下载管理。
- QQ 音乐与酷狗支持搜索、专辑 / 歌手 / 歌单详情和在线歌词。QQ 优先使用随原文返回的译文，缺失时尝试补查。酷狗默认优先获取 KRC 逐字歌词，内容不可用时回退到 LRC。旧配置会保留已保存的顺序，想优先使用逐字歌词，可在歌词格式排序中将 KRC 移到 LRC 前面。
- 在线功能使用**非官方接口**，可能随服务方调整而失效。使用者应查看并遵守各服务方的条款。

</details>

## 系统要求与当前边界

- **系统**：Windows 10 / 11，64 位。
- **不需要额外运行时**：播放本身不依赖 WebView2（只有「官方网页登录」入口会调用系统已装的 WebView2）。
- **需要自备音乐文件**：Sumi 不带曲库，也不提供音乐下载，本地曲库需指向你自己的音乐目录。
- **仅 Windows**：暂无 macOS / Linux / 移动端版本；在线功能依赖第三方服务，可用性不由本项目保证。
- **Windows N 版**：动感封面依赖系统自带的 Media Foundation，N 版需另装微软的 Media Feature Pack；其余功能不受影响。

## 当前进度

### 已可用

| 模块 | 内容 |
| --- | --- |
| 本地播放与音频 | 多格式解码、CUE 分轨、WASAPI 独占、IIR/FIR EQ、响度均衡、变速变调、A-B 循环、定时关闭、听歌识曲 |
| 曲库与整理 | 多目录监听、歌单 / 队列 / 历史、批量元数据编辑、聆听统计、WebDAV 与媒体服务器配置/测试 |
| 歌词 | 逐字高亮、翻译与逐行音译、四种全屏布局、桌面歌词 / 灵动岛 / 任务栏歌词、本地歌词库 |
| 系统集成 | 主题与封面取色、自定义窗口壁纸、中英双语、全局快捷键、HTTP/HTTPS/SOCKS5 代理、SMTC 与任务栏、本地 MCP / VCP 控播、Last.fm 集成 |
| 在线音乐 | 网易云登录、每日推荐、私人 FM、心动模式、云盘、评论、下载管理，以及 QQ 音乐 / 酷狗搜索、详情与歌词 |

### 打磨中

- **曲库与播放器细节** —— 行菜单、多 DPI 缩放、键盘焦点与音频设备切换的交互正在逐项对齐。
- **实时频谱** —— 已经能画，正在做性能基线与不同缩放下的视觉校准。
- **QQ / 酷狗登录与播放** —— [QQ 音乐](crates/sumi-qq-api/) 和 [酷狗音乐](crates/sumi-kugou-api/) 分别由独立的 Rust 库接入，支持非官方扫码登录、手动导入凭据和登录状态刷新。酷狗支持标准版和概念版。应用按平台使用 Windows DPAPI 保护凭据，支持队列播放、预加载、过期链接刷新、音质选择和下载解析。真实账号仍待实机验收，个人歌单和红心同步尚未接入。
- QQ / 酷狗歌词已用新版 release 和公开匿名样本完成真实接口验证；QQ 译文是否可用仍由歌曲和上游返回决定。
- **在线歌词** —— RC2 的自动模式会按歌词内容校验跨平台候选，校正稳定的时间偏移，并尝试补齐译文和罗马音。酷狗 KRC 支持读取内附的译文与罗马音。
- **Windows x64 更新** —— 从 RC1 升级仍需打开发布页下载安装包。RC2 在「关于软件」中支持选择通道、手动或启动时检查更新。点击「立即更新」后可取消下载，下载完成后会校验大小和 SHA-256，退出播放器并启动安装器。安装成功后会重新打开 Sumi。

### 路线图（TODO）

| 方向 | 说明 |
| --- | --- |
| 高级歌词 | 扩大跨平台匹配、注音与逐词音译、背景声部的实测覆盖，增加渲染模式 |
| 媒体服务器 | Subsonic / Navidrome / Jellyfin / Emby 曲库浏览与聚合（已支持配置、测试及队列解析播放） |
| 分发 | Windows 应用内升级实机验收、代码签名、自动回退和 macOS / Linux 发行构建（Linux 平台适配层与 CI 已建立） |
| AutoMix | 目前是固定 500 ms 交叉淡化；自动选点、节拍对齐、混音组件管理尚未实现 |
| 听歌生态 | Last.fm 真实账号验收、Discord 状态 |
| 插件 | 原生插件宿主、权限模型与第三方扩展 |

## 获取与体验

> **升级到 RC2 前**，请完全退出 Sumi，备份整个数据目录（Windows 默认为 `%LOCALAPPDATA%\Sumi`，可通过 `SUMI_DATA_DIR` 指定）。如果你使用的是 v6–v9 数据库，首次启动时会自动升级到 v10。RC1 已使用 v10。Preview.4 无法打开 v10 数据库；如需回退，请恢复升级前的目录备份。便携配置备份不包含数据库。

现在有三个选择：

1. **直接下载** —— 下载 [RC2 Windows x64 安装包](https://github.com/Asaiuta/Sumi/releases/tag/v0.1.0-rc.2)。当前构建未签名，SmartScreen 会提示「未知发布者」，点「更多信息 → 仍要运行」即可。
2. **自己构建** —— 见下方折叠块，需要开发环境。
3. **提需求** —— 在 Issues 里说你想要什么功能或遇到了什么问题，比等更有效。

<details>
<summary>从源码构建（Windows，需要开发环境）</summary>

需要以下环境：

- Visual Studio C++ 构建工具
- PowerShell 7.4+
- `rustup`（本仓库通过 `rust-toolchain.toml` 固定了 Rust 版本）

```powershell
# 构建原生桌面应用并检查 Windows 运行库依赖
pwsh -NoProfile -File scripts/build-desktop.ps1

# 生成按用户安装的 Windows 安装包（需要 Inno Setup 6.7+）
pwsh -NoProfile -File scripts/package-installer.ps1

# 启动应用
pwsh -NoProfile -File apps/desktop-gpui/scripts/run.ps1
```

更详细的开发边界、运行参数与测试说明见 [apps/desktop-gpui/README.md](apps/desktop-gpui/README.md) 与 [docs/testing.md](docs/testing.md)。

</details>

## 底层驱动

本项目的音频处理与重采样管线基于自研的纯 Rust 音频引擎 [audio-engine-core](https://github.com/Asaiuta/audio-engine-core) 构建。如果你对底层 DSP 算法或无锁实时音频管线感兴趣，欢迎前往了解。

## 致谢

- [SPlayer](https://github.com/SPlayer-Dev/SPlayer) / [SPlayer-Next](https://github.com/SPlayer-Dev/SPlayer-Next) —— 项目设计、播放器体验与界面交互的参考
- [GPUI](https://www.gpui.rs/) —— 原生 GPU 加速桌面界面框架
- [NeteaseCloudMusicApi](https://github.com/neteasecloudmusicapienhanced/api-enhanced) —— 网易云音乐 API 参考
- [KuGouMusicApi](https://github.com/MakcRe/KuGouMusicApi) / [qq-music-api](https://github.com/yakult-green-tea/qq-music-api) —— 酷狗音乐与 QQ 音乐协议参考
- [applemusic-like-lyrics](https://github.com/Steve-xmh/applemusic-like-lyrics) —— Apple Music 风格歌词显示参考

## 开源许可

Sumi 以 [GNU Affero General Public License v3.0（AGPL-3.0）](https://www.gnu.org/licenses/agpl-3.0.html) 发布。界面设计源自 [SPlayer](https://github.com/SPlayer-Dev/SPlayer)，同样遵循 AGPL-3.0，许可副本见 `apps/desktop-gpui/assets/licenses/SPlayer-Next-AGPL-3.0.txt`。

- **修改与分发**：分发修改后的作品时须同样以 AGPL-3.0 授权，并提供完整的对应源代码。
- **派生作品**：整体仍受 AGPL-3.0 约束，须保留本项目的许可与版权声明。
- **署名**：须保留 Sumi 与 SPlayer 原作者及版权信息；可添加自己的署名，但不得移除或篡改原始声明。
- **免责**：本软件按「现状」提供，不附带任何形式的担保，详见 AGPL-3.0 第 15–17 条。

## 免责声明

部分在线功能使用非官方接口或依赖网易云音乐等第三方服务。相关平台独立运营，接口与服务可能变化或不可用；集成不代表平台认可或背书。Sumi 不附带音乐曲库，也不授予用户对第三方内容的权利。

开发者希望 Sumi 用于个人学习与研究，不希望将其用于商业目的；这仅表达项目使用意愿，不构成对 AGPL-3.0 已授予权利的额外限制。软件许可仍以 AGPL-3.0 为准。

使用者应确认自己有权访问和处理相关内容，并遵守适用法律、版权要求及第三方平台条款。软件按 AGPL-3.0 提供；除法律不允许排除的情形外，项目方不保证软件或第三方服务持续可用、无错误或符合特定需求。详见[用户协议与免责声明](docs/user-agreement.md)。
