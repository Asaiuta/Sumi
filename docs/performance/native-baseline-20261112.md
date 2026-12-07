# 原生基线 2026-11-12

> Historical standalone-service evidence. The HTTP/WS host and its service
> collectors were retired on 2026-12-03. Commands below document the original
> runs and are no longer current entrypoints. Use the [native collector](../../tools/performance/native/README.md)
> for the GPUI client; its metrics are not numerically comparable.

本文件记录一次完整的 Windows 原生采集，可作为后续回归的对照点。所有数字来自
同一次会话内的新鲜输出目录；`tools/performance/output/` 被忽略，不进版本库，
因此这里固化的只有数值与复现命令，原始样本保留在本机。

## 0. 主机与身份

| 项 | 值 |
|---|---|
| CPU | Intel Core i5-12500H，16 逻辑核 |
| RAM | 15.68 GiB |
| 窗口/显示器 | `\\.\DISPLAY5`，2560x1440，标称 165 Hz（`EnumDisplaySettings` 整型模式，非实测 VRR） |
| DPI | 96，客户端 1280x800 逻辑像素 |
| 桌面二进制 SHA-256 | `03f3ea2d3bc83b20689f3d39b2a1e6c85f67394f561d87f2ab441881fbf99fd3` |
| 二进制构建 | `cargo build -p sumi-desktop-gpui --release --locked --features native-probe` |
| 服务二进制 | `target/release/audio_server.exe`（2026-11-11 23:01） |
| PresentMon | 2.6.0 x64，SHA-256 `b2a706bc6ad475749e3b7e3409263aa1e6906d45bdcf993f6dbc0f660188f1af` |
| 曲库 | `D:\移动云盘挂载\15869685321\Music` |

`native-probe` 是可测构建，**不等于**生产二进制的字节身份；生产构建不含探针，
也不接受测量参数。跨版本比较必须先核对二进制哈希。

## 1. 真实曲库扫描（音频服务进程）

曲库清单同一次采集实测：593 个受支持文件（547 FLAC + 46 MP3），
23,135,983,213 字节（21.55 GiB）；索引 592 条，排除 1 个无法解析的条目。
元数据齐全度：title 592/592、artist 592/592、duration 592/592、album 588、封面 589。

| 运行 | 扫描耗时 | 索引 | 服务峰值 RSS | 峰值私有 | 峰值 CPU |
|---|---:|---:|---:|---:|---:|
| 冷（首次触碰该挂载） | 6124 ms | 592 | 35.7 MB | 26.4 MB | 3.5 % |
| 温（紧接重跑） | 3078 ms | 592 | 36.0 MB | — | 0.9 % |

**不可比警告。** `README.md` 记录的「594 文件 / 23.14 GB → 1.18 s、峰值 RSS
约 33 MB」是本地磁盘口径；本表语料规模几乎相同（23.14 GB 十进制），但存储后端
是移动云盘的挂载卷（虚拟文件系统），逐文件 `stat` 远慢于本地 NTFS。
因此上表的 6.1 s / 3.1 s **不能**读作相对 1.18 s 的性能回退；内存口径可以对照
（35.7 MB vs 33 MB 同一量级）。要判扫描回退，必须在本地磁盘上跑同一语料。

实测该挂载顺序读吞吐约 146 MB/s，说明差异不在顺序数据面，而在元数据操作。

## 2. 真实歌曲播放内存：streaming 与 legacy 两条路径

单曲 `aethoro - Arielle's Wish.flac`（114.6 MB，707 s，24-bit），
3 分钟连续播放，每 1 s 采样一次进程指标，DSP 压力档全开：

| 路径 | 峰值工作集 | 峰值私有提交 | 总 CPU | 首声时间 | underrun |
|---|---:|---:|---:|---:|---:|
| streaming（生产默认 `streaming_first_buffer=true`） | **40.0 MiB** | — | 7.86 s / 190 s | 977 ms | 0 |
| legacy 全量解码（`AUDIO_STREAMING_FIRST_BUFFER=false`） | **555.3 MiB** | 545 MiB | 9.72 s / 200 s | 6023 ms | 0 |

两条路径 `underrun`、`shortfall`、`monotonic reset` 均为 0，`pass=true`。
差距来自整轨 f64 解码 vs 有界 PCM 窗口，与
`crates/sumi-application/src/settings.rs` 中该开关的注释一致：关掉它会把与时长无关的
~4 MiB 窗口变成整轨解码。

复现：

```powershell
# 历史运行使用该环境变量，当前命令入口见下方 npm alias。
$env:AUDIO_STREAMING_FIRST_BUFFER='true'
npm --prefix tools/performance run perf:sumi-playback-stability -- `
  --track "D:\...\aethoro - Arielle's Wish.flac" `
  --server target/release/audio_server.exe `
  --output-dir baseline-real-flac-stream --minutes 3 --sample-ms 1000
```

注意：`perf-utils.cjs` 默认把 `AUDIO_STREAMING_FIRST_BUFFER` 设为 `false`，
所以**不显式设置时测的是 legacy 路径**，不是用户实际跑的那条。

## 3. 桌面应用：CPU 与内存（embedded，9/9 场景 `comparison_eligible=true`）

3 个场景 × 3 次重复，每次 30 s，0.5 s 采样，`--require frames gpu`，干净主机
（无构建进程、可用内存 > 2 GiB）。

| 场景 | UI CPU（单核 %） | UI RSS（末次） | 私有工作集（末次） | RSS 净增/30 s |
|---|---:|---:|---:|---:|
| playing-normal-full | 21.5 – 23.9 | 122.0 MiB | 48.4 MiB | +0.14 ~ +1.71 MB |
| playing-timed-full（1000 行逐字 YRC） | 42.5 – 46.3 | 127.7 MiB | 54.0 MiB | +0.12 ~ +0.29 MB |
| paused-full | 3.1 – 3.5 | 118.9 – 122.9 MiB | 41.1 – 49.3 MiB | −4.25 ~ +0.15 MB |

解读边界：

- `70 MiB` 目标说的是 **RSS**，不是私有工作集。当前播放稳态 RSS 121–128 MiB，
  约 1.75 倍；私有工作集 48–54 MiB 才是「真正独占」部分，两者不可互换。
- 30 s 窗口内的净增不构成泄漏结论，只是「没有明显单窗跳变」。泄漏判定需要
  分钟级 soak。
- 逐字歌词场景 CPU 翻倍（44 % vs 23 %），是当前最大的单核开销来源，也是
  最值得优先剖析的路径。
- `paused-full` 不产出帧，`frames=unavailable` 属预期；覆盖率检查已排除该场景。

复现：

```powershell
python tools\performance\native\run.py --architecture embedded --mode audio `
  --binary target\release\sumi-desktop-gpui.exe `
  --presentmon C:\Tools\PresentMon-2.6.0-x64.exe `
  --out tools\performance\output\native-base-20261112-c `
  --scenarios playing-normal-full playing-timed-full paused-full `
  --seconds 30 --repeat 3 --settle 3 --input-trials 0 --require frames gpu
```

需要管理员令牌或 `Performance Log Users` 组，否则 PresentMon 退出码 6。

## 4. 帧与呈现（PresentMon 2.6.0，标称 165 Hz）

| 场景 | 行数 | present 间隔 p50 / p95 / p99 | 显示延迟 p50 / p95 | 显示间隔 p50 / p95 | 未显示呈现 | 1.5×刷新间隔超限 |
|---|---:|---|---|---|---:|---|
| playing-normal-full ×3 | 1738 – 1791 | 6.23–6.45 / 13.8 / 502–513 ms | 13.9 / 18.7 ms | 7.0–7.2 / 22.4 ms | 18.7 – 24.6 % | 未声明连续 |
| playing-timed-full ×3 | 4208 – 4249 | 6.3 / 13.3 / 14.2–14.7 ms | 14.1 / 17.4 ms | 6.6–6.9 / 20.0 ms | 17.5 – 19.2 % | 1157–1177 / ~3400 |

读法（重要）：

- present 间隔 p50 ≈ 6.3 ms ≈ 158 fps，说明应用**以高于刷新率的速度呈现**；
  18–25 % 的「未显示」是合成器在 165 Hz 下丢弃的多余呈现，不是渲染失败。
- 逐字歌词场景 p99 稳定在 14.2–14.7 ms，正常播放场景 p99 出现 500 ms 级尾部
  （每次 30 s 窗口约 18 行），需要单独定位；不要把 p99 当成持续掉帧率。
- 「1.5×刷新间隔超限」是节奏缺口计数，工具本身注明不等于物理掉帧数。
- CPU busy / GPU 字段是 PresentMon 代理量，**不是**插桩的 GPUI 布局/绘制耗时。

## 5. 播放响应（隔离服务，真实 114 MB FLAC，in-window streaming）

| 操作 | n | p50 | p95 | max |
|---|---:|---:|---:|---:|
| load → 首次推进 | 3 | 64.3 ms | 64.3 ms | 67.2 ms |
| resume → 首次推进 | 3 | 60.5 ms | 60.5 ms | 67.5 ms |
| resume → first_position_advanced | 3 | 7 ms | 7 ms | 13 ms |
| seek 收敛 | 9 | 68.1 ms | 296.0 ms | 356.9 ms |
| 窗口内后退 seek | 2 | 53.9 ms | 53.9 ms | 67.6 ms |
| queue play_next → 推进 | 1 | 801.6 ms | — | — |

`queue_play_next` 只有 1 个样本，且该次队列请求自身耗时 4020 ms，
不能代表稳态换曲延迟。HTTP 请求延迟 p50 为 2–4 ms，说明上表主要是
加载/解码/输出准备，而非接口开销。

## 6. 本次修掉的工具缺陷

两个都会让基线「看起来有数、其实是空的」：

1. `tools/performance/scripts/service/sumi-playback-latency-benchmark.cjs`
   `measureSubGates` 内部的 `stabilitySummary` 未随返回值暴露，
   `runBenchmark` 引用它触发 `ReferenceError`，导致每次跑完都丢掉整个
   `summary` 块（`baseline-streaming-001` 的 `pass=false` 正是此因）。
   已修复并加断言覆盖。
2. `tools/performance/native/metrics.py` 只认旧列名
   `CPUStartQPCTime` / `DisplayLatency` / `DisplayedTime`；
   PresentMon 2.6 在 `--qpc_time_ms` 下输出
   `CPUStartQPCTimeInMs` / `MsUntilDisplayed`，且不再有 `DisplayedTime`。
   结果：即使 ETW 权限齐备、CSV 完好，也被判
   `unsupported PresentMon CSV schema`，`frames` 永远 `unavailable`。
   这解释了仓库内**历史上所有** native 运行的 `frames=false`。
   已改为双 schema 兼容，并补 `test_presentmon_2_6_qpc_schema_parses`。

## 7. 已知缺口

- **暂停态 seek 可疑。** transport 探针在 `paused-full` 场景之后的第一轮
  `seek`（目标 5.0 s）连续两次运行都失败：`current_time` 停在 0.09 s，
  轮询 98 / 146 次后 5 s 超时；同轮后续 pause/seek/play 均正常。
  现象稳定复现但根因未定，暂不下结论。
- **无输入延迟基线。** `--input-trials 0`，PostMessage → 客户端截图那条链路未采集。
- **无分钟级 soak。** 最长连续播放 3 分钟；泄漏与长时程抖动都未验证。
- **无 callback 截止时间直方图。** 服务诊断不暴露，任何 DAC 延迟宣称都无依据。
- **GPU 只到分配口径。** PDH 记录的是进程分配，不是物理 VRAM 驻留。
- **单机、单语料、单次会话。** 上述全部数字不代表其他磁盘、冷缓存、WebDAV
  或异常标签文件。

## 8. 与旧文档的关系

- `docs/performance/real-library-benchmark.md` — 本地磁盘扫描口径，本节 §1 不可与之直接比较。
- `docs/performance/playback-latency-benchmark.md` — Electron/WebAudio 对照与历史矩阵。
- `tools/performance/native/README.md` — 采集器语义与不可用项的权威定义。

## 9. 逐字歌词的 CPU 剖析（2026-11-12 追加）

§3 里逐字场景比普通场景多出一倍 CPU（44 % vs 23 %）。结论先给：
**卡拉OK 绘制并不更贵，贵在帧数。**

### 9.1 单帧成本：逐字反而更低

| 场景 | 帧数/30 s | fps | CPU | **ms/帧** | GPU busy p50 | CPU busy p50 |
|---|---:|---:|---:|---:|---:|---:|
| playing-normal-full | 1738–1791 | 57.9–59.7 | 21.5–23.9 % | **3.64–4.00** | 0.64 ms | 5.80 ms |
| playing-timed-full | 4208–4249 | 140.3–141.6 | 42.5–46.3 % | **3.03–3.27** | 0.58 ms | 5.95 ms |

PresentMon 逐帧数据里 `MsCPUBusy`、`MsGPUBusy`、`MsInPresentAPI` 两个场景
p50 几乎一致，说明渲染端每帧工作量相同。所以 2 倍 CPU ≈ 2.4 倍帧数 × 0.85 倍单帧成本。

### 9.2 帧结构的差异

按秒统计 present 数：

```text
3 2 144 2 151 3 6 153 2 138 3                  # playing-normal-full：每 3 s 一次约 150 fps 爆发
140 139 139 146 140 134 142 140 145 144 135    # playing-timed-full：33 s 不间断
```

普通歌词的帧只由弹簧运动驱动，行间自然入睡；逐字歌词由
`desktop_lyrics::timing::Timeline::wake` 在词区间内持续返回 `Wake::Frame`，
经 `player/lyrics.rs` 的 `schedule()` 每帧调用 `window.request_animation_frame()`，
因此整个播放期间没有空闲帧。最长空档：普通场景 1013 ms，逐字场景 24 ms。

YRC fixture 的节奏：1000 行 × 5000 ms，每行 54 个字各 92.6 ms，字与字首尾相接。
属于真实卡拉OK 量级，不是人为拉满。

### 9.3 CPU 与帧数的线性模型

对 6 个 playing 场景做最小二乘：

```text
CPU% = 7.11 + 0.2652 * fps      R² = 0.9881
=> 每帧约 2.65 ms 的单核开销
```

斜率即单帧成本，截距是与帧无关的常驻开销。`paused-full` 实测 3.1–3.5 % 低于截距，
因为它既没有帧也没有音频回调，说明截距里的两条线不能直接相减；
本模型只用于 playing 场景内插。

### 9.4 可行动的杠杆

每帧成本已与普通场景持平，唯一下降空间是帧数：

| 目标帧率 | 预测 CPU | 相对现状 |
|---|---:|---:|
| 140（现状） | 44.3 % | — |
| 120 | 38.9 % | −5.4 |
| 90 | 31.0 % | −13.4 |
| **60** | **23.0 %** | **−21.4** |

改法：在 `player/lyrics.rs` 的 `schedule()` 里给 `Wake::Frame` 加绘制预算，
未到预算时不请求动画帧，而是用现有 `schedule_deadline` 的定时器路径在预算点唤醒。

代价是淡入边缘的步进：字宽约 22 px、字时长 92.6 ms 时扫过速度约 237 px/s，
60 fps 下 4.0 px/帧，140 fps 下 1.7 px/帧。淡入本身是渐变带，60 fps 是通用 UI 惯例。
保守可取 90 fps（−13.4 点，2.6 px/帧）。

尚未实施：这是可见行为变更，需先定目标帧率，改完重跑 §3 的同一命令验证。

## 10. 指标总表

本节是本次基线的唯一汇总入口。所有数字同属一个会话（2026-11-12 00:45–01:20），
可直接互相对照；跨会话比较前先核对 §0 的哈希与主机。

### 10.1 桌面应用逐场景（embedded，30 s/次，0.5 s 采样，9/9 合格）

| 场景 | 次 | 帧数 | fps | CPU 单核 % | CPU 秒 | RSS 末次 MiB | 私有 WS MiB | RSS 净增 MiB |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| playing-normal-full | 1 | 1791 | 59.7 | 23.87 | 7.156 | 122.0 | 48.4 | +1.6 |
| playing-normal-full | 2 | 1738 | 57.9 | 22.86 | 6.859 | 121.9 | 48.3 | +0.1 |
| playing-normal-full | 3 | 1768 | 58.9 | 21.46 | 6.438 | 122.0 | 48.4 | +0.2 |
| playing-timed-full | 1 | 4208 | 140.3 | 44.53 | 13.359 | 127.8 | 54.0 | +0.2 |
| playing-timed-full | 2 | 4210 | 140.3 | 42.50 | 12.750 | 127.8 | 54.1 | +0.1 |
| playing-timed-full | 3 | 4249 | 141.6 | 46.25 | 13.875 | 127.7 | 54.0 | +0.3 |
| paused-full | 1 | 0 | — | 3.54 | 1.062 | 122.9 | 49.3 | −0.5 |
| paused-full | 2 | 0 | — | 3.07 | 0.922 | 118.9 | 41.1 | −4.1 |
| paused-full | 3 | 0 | — | 3.49 | 1.047 | 119.4 | 41.2 | +0.1 |

### 10.2 帧与呈现 ms（PresentMon 2.6.0）

| 场景 | 次 | present p50 | p95 | p99 | 显示延迟 p50 | p95 | 显示间隔 p50 | 未显示 | 1.5×超限 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| playing-normal-full | 1 | 6.23 | 13.88 | 512.68 | 13.91 | 18.69 | 7.18 | 24.6 % | 未声明 |
| playing-normal-full | 2 | 6.41 | 13.83 | 502.41 | 14.04 | 18.52 | 7.08 | 18.7 % | 未声明 |
| playing-normal-full | 3 | 6.45 | 13.82 | 503.36 | 14.04 | 18.62 | 7.00 | 20.4 % | 未声明 |
| playing-timed-full | 1 | 6.35 | 13.36 | 14.63 | 14.12 | 17.81 | 6.87 | 18.9 % | 1177/3411 |
| playing-timed-full | 2 | 6.32 | 13.31 | 14.17 | 14.09 | 15.82 | 6.62 | 17.5 % | 1157/3471 |
| playing-timed-full | 3 | 6.35 | 13.32 | 14.66 | 14.01 | 17.35 | 6.78 | 19.2 % | 1160/3433 |
| paused-full | 1–3 | — | — | — | — | — | — | — | 无帧 |

### 10.3 逐帧 CPU / GPU（PresentMon 帧内计数）

| 场景 | MsCPUBusy p50 | p95 | MsGPUBusy p50 | p95 | MsInPresentAPI p50 |
|---|---:|---:|---:|---:|---:|
| playing-normal-full | 5.80 – 6.02 | 13.38 – 13.50 | 0.59 – 0.65 | 1.27 – 1.31 | 0.35 – 0.36 |
| playing-timed-full | 5.91 – 5.95 | 12.93 – 12.97 | 0.58 – 0.63 | 1.26 – 1.29 | 0.34 |

两族 p50 几乎重合 → **每帧渲染工作量相同**，逐字的额外 CPU 来自帧数。

### 10.4 GPU（PDH，逐引擎/逐适配器）

| 场景 | 3D p50 % | 3D p95 % | 3D max % | dedicated MB | shared MB |
|---|---:|---:|---:|---:|---:|
| playing-normal-full | 0.020 – 0.056 | 0.75 – 2.06 | 0.79 – 2.58 | 27.34 – 27.37 | 4.35 – 4.37 |
| playing-timed-full | 0.754 – 0.756 | 0.79 – 0.82 | 0.81 – 3.10 | 34.22 – 34.37 | 3.98 – 4.11 |
| paused-full | 0.000 | 0.000 | 0.000 | 34.37 | 4.46 |

显存分配在逐字场景多占 ~7 MB，与更大的字形缓存一致；这是**进程分配**，不是物理 VRAM 驻留。

### 10.5 真实歌曲播放内存（114.6 MB FLAC，3 min，DSP 全开）

| 路径 | 峰值工作集 | 首采样 | 末采样 | 峰值私有 | 总 CPU | 首声 | 加载 | underrun | reset |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| streaming（生产默认） | 39.98 MiB | 38.79 | 39.66 | 28.04 MiB | 7.859 s / 188.5 s | 977 ms | 10.3 ms | 0 | 0 |
| legacy 全量解码 | 555.27 MiB | 555.27 | 553.78 | 544.54 MiB | 9.719 s / 193.9 s | 6023 ms | 78.6 ms | 0 | 0 |

### 10.6 真实曲库扫描（音频服务进程）

| 运行 | 支持文件 | 语料 | 扫描耗时 | 任务耗时 | 索引 | 峰值 RSS | 峰值私有 | CPU 秒 | 线程 |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 冷 | 593 | 21.55 GiB | 6124 ms | 6088 ms | 592 | 34.03 MB | 25.16 MB | 2.188 | 37 |
| 温 | 593 | 21.55 GiB | 3078 ms | 3042 ms | 592 | 34.33 MB | 25.21 MB | 0.438 | 37 |

元数据：title/artist/duration 592/592，album 588/592，封面 589/592。

### 10.7 播放响应（隔离服务，真实 114 MB FLAC，44.1→48 kHz）

| 操作 | 指标 | n | p50 | p95 | max |
|---|---|---:|---:|---:|---:|
| load → 首次推进 | time_to_progress_ms | 3 | 64.31 | 64.31 | 67.23 |
| load 请求本身 | request_latency_ms | 3 | 4.14 | 4.14 | 4.69 |
| resume → 首次推进 | time_to_progress_ms | 3 | 60.53 | 60.53 | 67.50 |
| resume → first_position_advance | ms | 3 | 7 | 7 | 13 |
| seek 收敛 | convergence_ms | 9 | 68.09 | 295.98 | 356.90 |
| seek → first_position_advance | ms | 9 | 5 | 250 | 323 |
| seek 请求本身 | request_latency_ms | 9 | 2.58 | 3.10 | 3.51 |
| 窗口内后退 seek | convergence_ms | 2 | 53.89 | 53.89 | 67.61 |
| queue play_next → 推进 | switch_to_progress_ms | 1 | 801.55 | — | 801.55 |
| queue play_next 请求本身 | request_latency_ms | 1 | 4020.73 | — | 4020.73 |

最后两行只有 1 个样本，且该次队列请求自身就花了 4 s，**不能**当稳态换曲延迟。

### 10.8 音频健康与 transport（embedded run）

| 项 | 值 |
|---|---|
| 场景音频状态 | 9/9 `collected`，`active_playback_verified=true`，`stable_stream_identity=true` |
| 健康 | 9/9 `no_reported_errors`，全部错误计数增量为 0 |
| 回调活动 | 单场景 30 s delta 3000（≈100/s，480 帧 @48 kHz = 10 ms） |
| 位置帧推进 | delta 1,440,000（= 30 s × 48 kHz） |
| transport 总体 | **`invalid`**（仅 cycle 0 seek 超时，其余 8 条合格） |
| pause | ack p50 24.65 ms（n=3）/ 观测 p50 50.39 ms（n=3） |
| seek | ack p50 25.47 ms（n=3）/ 观测 p50 52.74 ms（n=2） |
| play | ack p50 25.25 ms（n=3）/ 观测 p50 105.78 ms（n=3，含一次 2061 ms 异常） |

### 10.9 启动与内存账本

| 项 | 值 |
|---|---|
| 启动就绪 `startup_ready_ms` | 48 ms |
| 解码内存账本峰值 | 4.21 MB（上限 2048 MB，拒绝次数 0） |
| 观察者自身开销 | 1.047 CPU 秒 / 30 s 场景（≈3.5 % 单核），采集线程 1 ms 级 |
| 窗口 | 客户端 1280×800，DPI 96，标称 165 Hz，`\\.\DISPLAY5` |

### 10.10 覆盖清单

| 指标族 | 状态 | 说明 |
|---|---|---|
| UI CPU / RSS / 私有工作集 | ✓ 已冻结 | 9/9 场景合格 |
| 帧与呈现（含逐帧 CPU/GPU） | ✓ 已冻结 | PresentMon 2.6.0，ETW 已提权 |
| GPU 引擎与显存分配 | ✓ 已冻结 | 仅分配口径，非 VRAM 驻留 |
| 音频稳定性计数 | ✓ 已冻结 | 9/9 无上报错误 |
| 播放响应 | ✓ 已冻结 | 除 play_next 仅 1 样本 |
| 播放内存两条路径 | ✓ 已冻结 | 40 vs 555 MiB |
| 曲库扫描 | ✓ 已冻结 | 云盘挂载口径，耗时不可比本地磁盘 |
| 启动就绪 / 内存账本 | ✓ 已冻结 | 单次快照，非多轮统计 |
| **输入延迟** | ✗ 未采集 | `--input-trials 0` |
| **10 分钟长时程 soak** | ✗ 未采集 | 最长连续 3 min |
| **transport 门** | ✗ 未通过 | cycle 0 seek 超时，根因未定 |
| **CPU 分项（布局/绘制/光栅）** | ✗ 不可得 | 需 ETW/WPR profiler |
| **callback 截止时间直方图** | ✗ 不可得 | 服务诊断未暴露 |
| **DAC / 声学 / VRAM 驻留** | ✗ 不可得 | 只能报代理量 |

