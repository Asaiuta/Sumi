# 桌面应用与 Electron 播放器资源对照（2026-12-08）

同机、同窗口尺寸、同一首本地 FLAC、同规模曲库（592 首）的进程树对照。
用于支撑 `README.md`「资源占用」一节；原始采样 JSON 在 `.tmp/perf-ws/`
（按约定不进版本库），本文件固化数值、口径与复现命令。

内存以**专用工作集**（`PrivateWorkingSetSize`）为主：这就是任务管理器「内存」列
显示的那个数，读者可以自己对着看。`RSS` 把与系统 DLL 共享的页也算进来，跨应用
比较容易虚高，只作参考列出。私有提交（`PrivateUsage`）本轮已弃用，原因见 §2。

## 1. 被测对象

| 项 | 值 |
|---|---|
| Sumi | `target/release/sumi-desktop-gpui.exe`（测量时），SHA-256 `768e6dcd62c39306116c79fe513262e995e0fae396e852f4b06154a17034118a` |
| Sumi 构建 | `cargo build -p sumi-desktop-gpui --release --locked --features native-probe` |
| SPlayer-Next | `%LOCALAPPDATA%\Programs\SPlayer-Next\SPlayer-Next.exe`，FileVersion `1.2.1` |
| SPlayer-Next 配置 | **真实默认配置**：已登录，自建曲库 592 首（`library.db` 712 KB，含 23 条播放历史） |
| Sumi 曲库 | 扫描同一目录 `D:\移动云盘挂载\15869685321\Music`，592 首、21.5 GB，扫描耗时 1.1–3.1 s |
| 曲目 | `AURORA,HOYO-MiX - 挪德卡莱 Nod-Krai.flac`，53,822,785 B（51.3 MiB），260.3 s，SHA-256 `46d450ceecf9c2bd14a17be90d707308db366c1c90fd2b1fff28346d12147222` |

主机：Intel Core i5-12500H / 15.68 GiB / 2560×1440 / 96 DPI / RTX 4090 Laptop；
两边客户端区均为 1280×800 前台窗口。

## 2. 方法

- 采样器 `tools/performance/native/desktop_tree_compare.py`：psutil 递归取进程树，
  0.5 s 一次，启动后静置 15 s，连续采样 60 s，取中位数。
- 内存两项分开报：`private_ws`（专用工作集，主指标，psutil 的 `uss`，与
  `GetProcessMemoryInfo` 的 `PROCESS_MEMORY_COUNTERS_EX2.PrivateWorkingSetSize`
  和 PDH `\Process(*)\Working Set - Private` 三方校验一致）、`rss`（工作集，
  含共享页，参考）。`peak_private_ws` 是启动 30 s 窗口内的峰值。
- **私有提交（`PrivateUsage`）不再采用**：它把已提交但尚未触及的页（线程栈
  预留、驱动后备等）也算作占用，同一时刻能比专用工作集高一倍以上，且不是
  任务管理器「内存」列显示的数。上一版按它出表，读者对着任务管理器会对不上账。
- CPU 为进程树求和、相对上一次采样的百分比，即单核口径。
- 冷启动三项同一个检测器：主窗口可见（20 ms 轮询）→ 首个有内容的画面
  （像素标准差 > 3，排除空白窗口壳）→ 画面稳定（连续 3 次抓帧差异 ≤ 1.5 灰阶）。
  动画页面永不「稳定」，此时该列留空而不是编一个数。
- GPU 走 PDH `typeperf`：`\GPU Process Memory(*)\Dedicated/Shared Usage` 与
  `\GPU Engine(*)\Utilization Percentage`，按进程树 pid 过滤实例，1 s 一次、
  60 个样本取中位。该计数器只读、不需要提权。
- Sumi 侧由 `native-probe` 通道驱动：扫描同一目录 → 入队 → `play`；播放态
  测两档 UI（音乐库页、全屏播放页）。
- SPlayer-Next 侧命令行传入该 FLAC 冷启动，由其 `system:open-files` 开始播放；
  截图确认底部播放条处于播放态。
- 全部场景跑两轮（输出目录后缀 `-1`、`-2`）取区间，全屏播放页那档跑一轮。

## 3. 结果

### 3.1 内存（专用工作集为主）

| 场景 | Sumi | SPlayer-Next 1.2.1 | 倍数 |
|---|---:|---:|---:|
| 空闲 · 专用工作集 | 32.4–33.2 MiB | 216.7–219.7 MiB | 6.5–6.8× |
| 播放中 · 专用工作集（音乐库页） | 46.7–53.3 MiB | 228.7–229.4 MiB | 4.3–4.9× |
| 播放中 · 专用工作集（全屏播放页） | 52.9 MiB | 同上 | 4.3× |
| 启动 30 s 内峰值 · 专用工作集 | 28.8–33.3 MiB | 244.6–289.2 MiB | — |
| 空闲 · RSS（参考） | 93.7–94.7 MiB | 528.0–532.7 MiB | 5.6–5.7× |
| 播放中 · RSS（参考） | 117.8–129.1 MiB | 540.5–544.8 MiB | 4.2–4.6× |

Sumi 的专用工作集只有 RSS 的三分之一左右，差额是与系统 DLL 共享的映射页——
这部分两边都有，但 Electron 侧绝对量大得多，所以两个口径下的倍数不同。

SPlayer-Next 的启动峰值高于稳态，是 Chromium 启动阶段的一次性装载；Sumi 的启动
峰值反而低于播放稳态，因为 30 s 窗口内封面、歌词与音频缓冲还没全部驻留。这一列
只代表启动窗口，不是全程峰值。

### 3.2 CPU 与进程结构

| 指标 | Sumi | SPlayer-Next 1.2.1 | 倍数 |
|---|---:|---:|---:|
| 空闲 · CPU 中位（单核 %） | 0.0–3.0 | 0.0 | — |
| 播放中 · CPU 中位 | 5.9–6.0 % | 27.5–35.8 % | 4.6–6.0× |
| 播放中 · CPU 峰值 | 23.7–39.3 % | 115.2–169.2 % | — |
| 进程数 | 1 | 4 | — |
| 线程数 | 59–77 | 210–214 | 2.7–3.6× |
| 句柄数 | 651–873 | 2749–2773 | 3.2–4.2× |

CPU 只能看量级：Sumi 播放态停在音乐库页或全屏封面页，SPlayer-Next 播放态停在
它自己的首页（含在线推荐与动效）。同一「播放中」标签下两边渲染的内容不同。

### 3.3 GPU

| 指标 | Sumi | SPlayer-Next 1.2.1 |
|---|---:|---:|
| 空闲 · 专用显存 | 26.4 MiB | 92.5–94.2 MiB |
| 播放中 · 专用显存 | 30.3 MiB | 35.5–35.7 MiB |
| 播放中 · 专用显存（全屏播放页） | 38.5 MiB | — |
| 共享内存（系统侧） | 3.0–3.2 MiB | 3.3–3.5 MiB |
| GPU 引擎利用率中位 | 0.0–0.1 % | 0.0–0.2 % |

引擎利用率在 1 s 粒度下接近 0：静态界面按需重绘，不足以在 PDH 采样上留下
可读占用。这一列只能说明「不持续占用 GPU」，不能反推帧率。

### 3.4 冷启动

| 阶段 | Sumi | SPlayer-Next 1.2.1 |
|---|---:|---:|
| 进程启动 → 主窗口可见 | 462–624 ms | 1012–1251 ms |
| → 首个有内容画面 | 590–1218 ms | 1222–1433 ms |
| → 画面稳定 | 1180–2000 ms | 2134–3349 ms |

## 4. 边界

- Sumi 是 `native-probe` 测量构建，**不是**生产二进制的字节身份；生产构建不含
  探针，内存量级一致但不能据此声称字节等同。
- Sumi 侧本次**未登录**、外部请求被 `127.0.0.1:9` 阻断；SPlayer-Next 用真实登录
  态在线运行。这条差异对 SPlayer-Next 不利（在线态本来就多一层），保留是因为
  主人要的就是「登录建库过的版本」这一侧的真实占用。
- 曲库两侧都是 592 首同一目录，但 SPlayer-Next 只索引它自己的库，
  Sumi 是本次新建的数据目录，双方缓存状态不同。
- 未测帧率与交互延迟：PresentMon 需要管理员 ETW 权限，非提权运行时
  `--process_name` 拿不到任何 present 事件（已实测，无输出）。要给真帧率得
  提权后重跑。
- 「播放中」CPU 的界面状态不对等，见 3.2 说明；不要把它当成纯架构差异。
- `peak_private_ws` 只覆盖启动后 30 s，不是全程峰值：Sumi 播放稳态
  （46.7–53.3 MiB）就高于它（28.8–33.3 MiB）。
- 采样条件是两个应用都在**前台可见**、正在播放。Windows 会对最小化或不活跃
  进程 trim 工作集，任务管理器里看到的数可能再低一截；专用工作集本身就是随
  状态浮动的量，不是常量。

## 5. 与上一版（私有提交口径）的差异

上一版主指标是私有提交，同一台机器、同一曲目、同一采样器，只换了口径，数值
差一倍以上——**是口径差异，不是优化结果**。两版不可混用：

| | 上一版（已废弃） | 本版 |
|---|---|---|
| 主指标 | 私有提交 `PrivateUsage` | 专用工作集 `PrivateWorkingSetSize` |
| Sumi 空闲 | 116.1–116.7 MiB | 32.4–33.2 MiB |
| SPlayer-Next 空闲 | 404.6–413.4 MiB | 216.7–219.7 MiB |
| Sumi 二进制 | `3af33f7f…` | `768e6dcd…`（`sumi.rc` 增加版本资源） |
| 原始采样 | `.tmp/perf-real/` | `.tmp/perf-ws/` |

更早那一组（Sumi 9 首 fixture vs SPlayer-Next 空配置未登录，RSS 97.7 / 444.4）
同样不可与本版混用。

## 6. 复现

```bash
# 1) 测量构建
pwsh -NoProfile -File scripts/cargo.ps1 build -p sumi-desktop-gpui --release --locked --features native-probe

# 2) 五组采样（每组约 90–110 s）：空闲、播放（库页）、播放（全屏播放页）、Electron 两档
TEMP=D:/AI/AudioPlayer/.tmp/perf-ws/tmp TMP=$TEMP \
  python tools/performance/native/desktop_tree_compare.py sumi idle --foreground --gpu \
  --binary target/release/sumi-desktop-gpui.exe \
  --library-root "<music dir>" --out <fresh>
TEMP=D:/AI/AudioPlayer/.tmp/perf-ws/tmp TMP=$TEMP \
  python tools/performance/native/desktop_tree_compare.py sumi play --foreground --gpu \
  --binary target/release/sumi-desktop-gpui.exe \
  --library-root "<music dir>" --track "<track.flac>" --out <fresh>
TEMP=D:/AI/AudioPlayer/.tmp/perf-ws/tmp TMP=$TEMP \
  python tools/performance/native/desktop_tree_compare.py sumi play --foreground --gpu --open-player \
  --binary target/release/sumi-desktop-gpui.exe \
  --library-root "<music dir>" --track "<track.flac>" --out <fresh>
TEMP=D:/AI/AudioPlayer/.tmp/perf-ws/tmp TMP=$TEMP \
  python tools/performance/native/desktop_tree_compare.py electron idle --profile real --gpu \
  --app-bin "%LOCALAPPDATA%/Programs/SPlayer-Next/SPlayer-Next.exe" --out <fresh>
TEMP=D:/AI/AudioPlayer/.tmp/perf-ws/tmp TMP=$TEMP \
  python tools/performance/native/desktop_tree_compare.py electron play --profile real --gpu \
  --app-bin "%LOCALAPPDATA%/Programs/SPlayer-Next/SPlayer-Next.exe" \
  --track "<track.flac>" --out <fresh>

# 3) 记录在 target/release 的是探针构建，测完必须重建生产版
pwsh -NoProfile -File scripts/cargo.ps1 build -p sumi-desktop-gpui --release --locked
```

两个坑：`ELECTRON_RUN_AS_NODE=1` 必须从父进程环境清掉再启动 SPlayer-Next，否则
Electron 会以纯 Node 运行、把 FLAC 当 JS 入口执行；`--library-root` 与
`--binary` 的路径必须先绝对化，探针子进程的工作目录是它自己的运行目录。
