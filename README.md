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

> **开发预览中**：Sumi 目前专注于 Windows 桌面端体验打磨，暂未发布正式安装包，跨平台适配正在规划与推进中。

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

现代高颜值音乐播放器大多基于 Electron / WebView，常驻资源占用偏高；而传统轻量原生播放器往往界面偏旧、交互不够现代。

Sumi 采用 **Rust + GPUI** 从零构建，由 GPU 原生渲染桌面界面与细腻过渡动画，并在播放长音频时采用流式边解码边播机制，避免一次性将整首歌曲载入内存。

## 核心亮点

### 发烧级音频播放与工具箱

- **广泛格式与 CUE 分轨** —— 原生支持 FLAC、MP3、WAV、AAC、M4A、OGG、Opus、ALAC、APE、WV、AIFF 等常见无损与有损格式，并支持本地 **CUE 整轨分轨**（自动识别 UTF-8 / GB18030 / Shift-JIS 编码）。
- **专业输出与调音** —— 支持 **Windows WASAPI 独占模式**（绕过系统混音器）、64-bit 浮点 DSP 链路、**IIR / FIR 10 段均衡器**（含前级与预设）、音量均衡（响度标准化）以及下一曲无缝预载，可随时查看当前采样率、位深与输出设备状态。
- **实用播放工具** —— 内置**变速变调**（0.5x–2.0x 速率与 ±12 半音独立调节，支持音调同步）、**A-B 区间循环**、**定时关闭**（支持“播完当前歌曲再停”）以及**听歌识曲**（支持系统内录与麦克风识别）。

### 沉浸式播放页与歌词体验

- **四种全屏布局** —— 自由切换经典、全屏封面、全屏歌词与 Apple Music 风格布局，搭配封面模糊背景、自动沉浸模式与实时音乐频谱。
- **细腻的歌词控制** —— 支持逐字高亮、翻译与逐行音译、可调物理参数的弹簧滚动动画、时间偏移微调与制作信息排除规则；支持添加**本地歌词库**目录（优先匹配 TTML / LRC）。
- **独立桌面歌词** —— 悬浮置顶、一键锁定，支持双行显示、逐字高亮、描边与半透明背景遮罩，以及中 / 日 / 韩 / 英分语种字体配置。

### 本地曲库管理与聆听统计

- **省心的曲库组织** —— 添加音乐目录即可自动扫描并监听文件变化，支持按歌曲、艺人、专辑、文件夹树浏览与多碟分组，提供拼音与自然数字排序、页内筛选和批量操作。
- **内置元数据编辑器** —— 支持单曲及批量（最多 200 首）修改标题、艺人、专辑、封面与内嵌歌词，并支持联网匹配标签与封面。
- **聆听足迹统计** —— 查看近 90 天听歌热力图、偏好播放时段分布、无损曲目占比以及最常听的歌曲、专辑与歌手排行。

### 深度桌面集成与特色扩展

- **现代桌面体验** —— 支持浅色 / 深色 / 跟随系统 / 封面取色主题、自定义侧边栏、中英双语实时切换、全局快捷键、配置备份与恢复，深度融入 Windows 系统媒体控制（SMTC）、任务栏播放进度、缩略图控制与封面预览。
- **在线音乐（持续完善）** —— 支持网易云音乐账号登录（扫码、Cookie 或使用系统 WebView2 的官方网页登录）、每日推荐（含历史归档）、私人 FM（多模式与场景）、心动模式、云盘管理、歌曲热评以及可内嵌封面 / 标签 / 歌词的下载管理。多平台目录搜索也在持续演进中。
- **本地 AI 控播（MCP）** —— 内置默认关闭的本地 MCP 服务，支持密钥加密保护与一键配置主流 AI 客户端，让 AI 助手安全地搜索本地曲库并控制播放。

## 当前进度

| 模块 | 状态 | 说明 |
| --- | --- | --- |
| 本地播放、音频引擎与工具箱 | ✅ 可用 | 多格式解码、CUE 分轨、WASAPI 独占、IIR/FIR EQ、变速变调、A-B 循环、听歌识曲 |
| 本地曲库、标签编辑与统计 | ✅ 可用 | 多目录监听、歌单 / 队列 / 历史、批量元数据编辑、聆听足迹统计 |
| 歌词与 Windows 桌面集成 | ✅ 可用 | 全屏歌词、本地歌词库、桌面歌词、SMTC、任务栏集成、全局快捷键、本地 MCP |
| 在线音乐与媒体源 | 🚧 持续完善 | 网易云核心流程可用；QQ 音乐 / 酷狗目录浏览及 WebDAV 媒体源仍在推进 |
| 安装包与跨平台适配 | 🚧 规划 / 进行中 | 当前仅面向 Windows 桌面端，暂未发布正式安装包 |

## 获取与体验

目前尚未发布可直接下载的正式安装包，你可以点击页面右上角的 **Watch → Custom → Releases** 订阅后续发布通知。

<details>
<summary>开发者或尝鲜用户：从源码构建（Windows）</summary>

需要 Windows 10/11、Visual Studio C++ 构建工具、PowerShell 7.4+ 与 `rustup`。工作区通过 `rust-toolchain.toml` 固定 Rust 版本。运行播放器无需 WebView2，官方网页登录入口使用系统安装的 WebView2 Runtime。

```powershell
# 构建原生桌面应用并检查 Windows 运行库依赖
pwsh -NoProfile -File scripts/build-desktop.ps1

# 启动应用
pwsh -NoProfile -File apps/desktop-gpui/scripts/run.ps1
```

更详细的开发边界、运行参数与测试说明请参阅 [apps/desktop-gpui/README.md](apps/desktop-gpui/README.md) 与 [docs/testing.md](docs/testing.md)。

</details>

## 致谢

- [SPlayer](https://github.com/SPlayer-Dev/SPlayer) / [SPlayer-Next](https://github.com/SPlayer-Dev/SPlayer-Next) —— 项目设计、音乐播放器体验与当前界面交互的参考
- [GPUI](https://www.gpui.rs/) —— 原生 GPU 加速桌面界面框架
- [NeteaseCloudMusicApi](https://github.com/neteasecloudmusicapienhanced/api-enhanced) —— 网易云音乐 API 参考
- [applemusic-like-lyrics](https://github.com/Steve-xmh/applemusic-like-lyrics) —— Apple Music 风格歌词显示参考

## 开源许可

Sumi 以 [GNU Affero General Public License v3.0（AGPL-3.0）](https://www.gnu.org/licenses/agpl-3.0.html) 发布。界面设计源自 [SPlayer](https://github.com/SPlayer-Dev/SPlayer)，同样遵循 AGPL-3.0，许可副本见 `apps/desktop-gpui/assets/licenses/SPlayer-Next-AGPL-3.0.txt`。

- **修改与分发**：分发修改后的作品时须同样以 AGPL-3.0 授权，并提供完整的对应源代码。
- **派生作品**：整体仍受 AGPL-3.0 约束，须保留本项目的许可与版权声明。
- **署名**：须保留 Sumi 与 SPlayer 原作者及版权信息；可添加自己的署名，但不得移除或篡改原始声明。
- **商业使用**：分发或通过网络提供服务时，须按 AGPL-3.0 提供完整的对应源代码。本项目涉及第三方音乐服务，商业使用请自行评估法律风险。
- **免责**：本软件按「现状」提供，不附带任何形式的担保，详见 AGPL-3.0 第 15–17 条。

## 免责声明

本项目仅供个人学习与研究使用，禁止用于商业及非法用途。部分功能依赖第三方 API，使用者须自行确保其使用符合相关法律法规及服务协议。对于因使用本项目而产生的任何直接或间接后果，作者不承担任何责任。
