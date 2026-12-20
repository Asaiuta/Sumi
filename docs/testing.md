# 测试运行说明

从仓库根目录执行。推荐通过 `scripts/cargo.ps1` 运行测试（负责共享主仓库 `target/`、进程级 `.tmp/cargo-temp` 与 `sccache`），并与主仓库直接 `cargo` 统一共用 `D:\Rust\.cargo`。可用 `scripts/prune-cargo-cache.ps1` 定期清理过期增量缓存。普通测试不执行 `#[ignore]` 的设备、外部夹具和性能验收。按下面的具体入口选择验收，避免一次运行全部忽略测试。

独立构建目录在验证后的清理要求见 [仓库构建缓存约定](../.trellis/spec/backend/quality-guidelines.md#project-filesystem-boundary)。

通用 HTTP/WS 宿主和对应 smoke 已退役。应用行为由 Rust 服务测试、GPUI 投影测试和下方嵌入式音频集成入口验证；MCP 仅验证其自身声明的本机工具接口。旧服务的 HTTP 延迟、WebSocket 契约与独立进程基线不代表当前客户端验收。

## 日常回归

### 全工作区

Windows 上串行运行测试线程和测试可执行文件：`sumi-application` 全量测试进程在默认
并发以及 2 线程时都曾以 `STATUS_STACK_BUFFER_OVERRUN` 异常退出；CI 即使设为单测试线程，
仍有一次在执行测试可执行文件时以 `STATUS_ACCESS_VIOLATION` 退出。使用 `--jobs 1` 将 Cargo
启动的测试可执行文件也串行化。局部 PowerShell 进程可这样运行：

```powershell
$previousThreads = $env:RUST_TEST_THREADS
try {
    $env:RUST_TEST_THREADS = '1'
    pwsh -NoProfile -File scripts/cargo.ps1 test --workspace --locked --jobs=1
    if ($LASTEXITCODE -ne 0) { throw "Workspace tests failed: $LASTEXITCODE" }
} finally {
    $env:RUST_TEST_THREADS = $previousThreads
}
```

这条命令已经包含 `sumi-application` 的数据库测试和桌面端的投影测试；同一轮全量回归不要再重复执行下面的定向命令。

### 局部调试

仅在修改相应模块、需要缩短反馈周期时运行：

```powershell
# 数据库行为与 schema 检查
pwsh -NoProfile -File scripts/cargo.ps1 test -p sumi-application --lib app_database:: --locked

# 播放投影，不启动应用运行时或音频设备
pwsh -NoProfile -File scripts/cargo.ps1 test -p sumi-desktop-gpui --release service_adapter::state:: --locked
pwsh -NoProfile -File scripts/cargo.ps1 test -p sumi-desktop-gpui --release local_catalog:: --locked

# 设置加载/提交排序、显示草稿合并、失败回滚，不启动运行时或枚举音频设备
pwsh -NoProfile -File scripts/cargo.ps1 test -p sumi-desktop-gpui --release service_config::state:: --locked
```

### Rust 2024 定向检查

edition 迁移或相关 unsafe 边界修改时，按改动范围选择以下入口；这些命令是检查方法，不表示当前 checkout 已通过验收。

```powershell
# 当前平台的全部 workspace target 类型检查
pwsh -NoProfile -File scripts/cargo.ps1 check --workspace --all-targets --locked

# true-peak bench 的 unsafe 函数体内操作必须显式标记 unsafe
pwsh -NoProfile -File scripts/cargo.ps1 rustc -p sumi-bench --bench audio_truepeak_perf --locked -- -Dunsafe-op-in-unsafe-fn

# gate 评估与环境入口的定向单元测试
pwsh -NoProfile -File scripts/cargo.ps1 test -p sumi-bench --lib --locked bench_gate::

# 合成样本的 true-peak 快速数值断言与计时
pwsh -NoProfile -File scripts/run-release-bench.ps1 -Bench audio_truepeak_perf --quick
```

`--quick` 缩短样本和迭代次数；其计时不构成性能回归门禁或真实设备验收。gate 自检使用显式环境样本，公开 `evaluate_gate` 仍检查当前进程环境；边界说明见 [质量规范](../.trellis/spec/backend/quality-guidelines.md#realtime-benchmark-gate-contract)。

### 并发模型检查

PCM 发布/读取交错模型需要显式打开 `loom-tests` feature；它不包含在默认工作区测试中：

```powershell
pwsh -NoProfile -File scripts/cargo.ps1 test -p sumi-application --lib --features loom-tests loom_tests:: --locked
```

模型测试直接构造输入；真实服务接线保留在集成测试。schema 结构检查由 `app_database::schema::tests` 负责，`app_database::tests` 覆盖构造入口、连接约束和业务操作。迁移测试时保留原有失败场景；重复断言合并后仍须能定位具体字段或对象。

本地歌词索引并发夹具 `blocked_refresh_preserves_snapshot_reads_and_coalesces_admission` 中，手工构造供歌词索引匹配的 roots 必须与生产路径的 `canonicalize` 语义一致；否则 roots 索引键不匹配会导致测试等待环，不能据此认定生产死锁。该夹具已用 `ReleaseOnDrop` 和有界 gate 保证失败清理时释放 worker，避免断言失败后仍挂住测试。

## RC1 候选手动验收

- **升级与回退**：完全退出 Sumi，备份整个数据目录（Windows 默认为 `%LOCALAPPDATA%\Sumi`）。将 `SUMI_DATA_DIR` 指向另建的测试副本，启动候选构建，确认 v6–v9 数据库自动升级到 v10，重启后曲库、队列和偏好设置仍可用。Preview.4 无法打开 v10 数据库，回退测试须恢复升级前的目录备份；便携配置备份不包含数据库。
- **Windows 窗口预览**：播放带封面的歌曲，悬停任务栏图标并打开 Alt+Tab，检查两处均由系统显示窗口预览，缩略图播放按钮与任务栏进度仍可用。自定义封面预览和对应开关已移除。
- **断点续播**：用未完整缓存的在线长曲目，在中段暂停到原播放地址过期，再继续播放至需要重新取流。换链成功应从中断处继续，暂停期间换链不得自动播放。换链中切歌不得被旧曲目抢回；换链失败应能手动重试。
- **最近播放**：最近播放中同时包含本地歌曲和未下载的在线歌曲时，断网后从本地行起播，确认可播放、顺序和选中行正确。

## 选择显式验收

先列出目标，确认选择器匹配的测试，再执行对应一组：

```powershell
pwsh -NoProfile -File scripts/cargo.ps1 test -p sumi-application --lib --locked -- --ignored --list
pwsh -NoProfile -File scripts/cargo.ps1 test -p sumi-desktop-gpui --release --locked -- --ignored --list
pwsh -NoProfile -File scripts/cargo.ps1 test -p sumi-application --test stretch_callback --locked -- --ignored --list

# 三项嵌入式音频集成测试：本地静音 PCM、隔离数据目录、真实输出设备
cmd /c apps\desktop-gpui\scripts\build.cmd integration

# 独占设备启停、暂停恢复与 seek 节奏；执行期间保持默认输出设备空闲
pwsh -NoProfile -File scripts/cargo.ps1 test -p sumi-application --test wasapi_cadence --release --locked -- --ignored --test-threads=1
```

以下每行给出 Cargo 包、target 和测试选择器。显式验收使用 `-- --ignored --test-threads=1`；需要报告时使用新的仓库内路径，保留失败输出。

| 类型 | 包 / target | 测试选择器 | 前提与结果边界 |
|---|---|---|---|
| 嵌入式音频 | `sumi-desktop-gpui` 默认 target | `integration::` | 三项真实输出设备测试；使用上面的 `build.cmd integration` |
| MCP 音频接线 | `sumi-desktop-gpui` 默认 target | `fixture_search_play_pause_seek_and_release` | 真实设备、本地静音 PCM、队列替换与插入、分页和歌词封面 Resources |
| VCP 节点与授权 | `sumi-vcp` 与 `sumi-desktop-gpui` | `registers_allowed_commands_and_correlates_results_across_reconnect`、`grants_gate_replacement_independently_and_keep_search_readable` | Loopback 注册、重复请求、重连与宿主权限 |
| 播放中标签替换 | `sumi-application --lib` | `playing_and_paused_tracks_resume_position_after_file_replacement` | 真实输出设备；本地临时夹具 |
| WASAPI 周期 | `sumi-application --test wasapi_cadence` | `repeated_exclusive_streams_deliver_at_device_rate` | 默认设备支持 44.1/48/96 kHz 双声道独占；可设置 `SUMI_WASAPI_CADENCE_REPORT` |
| 全局热键 | `sumi-desktop-gpui` 默认 target | `native_registration_reports_conflicts_retires_events_and_releases_ownership` | 隔离原生桌面和全局热键所有权 |
| 媒体会话 | `sumi-desktop-gpui` 默认 target | `windows_session_clears_metadata_on_drop_and_republishes_when_recreated` | Windows 媒体会话；测试拥有的隐藏 HWND |
| 标签格式 | `sumi-application --lib` | `external_format_fixtures_roundtrip_tags_and_cover` | `SUMI_TAG_FIXTURES` 内提供 `original.wav/aiff/flac/mp3/ogg/opus`；`SUMI_TAG_FORMATS` 可选择格式。外部 PCM 对照另行执行 |
| 下载格式 | `sumi-application --lib` | `downloaded_containers_roundtrip_tags_cover_and_lyrics` | `SUMI_DOWNLOAD_FORMATS` 内提供格式夹具；外部 PCM 对照另行执行 |
| 大文件标签 | `sumi-application --lib` | `large_wave_edit_streams_audio_without_retaining_it` | 写入 512 MiB 临时 WAV；检查仓库内剩余空间 |
| 列表性能 | `sumi-desktop-gpui` 默认 target | `fifty_thousand_sort_filter_benchmark` | release；50,000 行投影计时 |
| EQ 回调性能 | `sumi-application --lib` | `toolbox_callback_matrix` | release；新的 `SUMI_TOOLBOX_CALLBACK_REPORT` 文件。软件回调计时，不代表设备交付验收 |
| Stretch 回调 | `sumi-application --test stretch_callback` | `production_callback_matrix` | release；新的 `SUMI_STRETCH_REPORT` 文件。包含分配/释放观察和软件节奏矩阵 |
| Stretch 听音样本 | `sumi-application --test stretch_callback` | `render_listening_samples` | `SUMI_STRETCH_MUSIC` 指向用户选择的本地音乐，`SUMI_STRETCH_LISTEN` 指向尚不存在的输出目录；生成样本本身不证明听音质量 |

例如执行 EQ 软件回调矩阵，变量只作用于当前 PowerShell 进程，并在结束后恢复：

```powershell
$reportDirectory = Join-Path (Get-Location) ('.tmp/test-reports/' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $reportDirectory | Out-Null
$previousReport = $env:SUMI_TOOLBOX_CALLBACK_REPORT
try {
    $env:SUMI_TOOLBOX_CALLBACK_REPORT = Join-Path $reportDirectory 'toolbox.json'
    pwsh -NoProfile -File scripts/cargo.ps1 test -p sumi-application --lib --release --locked toolbox_callback_matrix -- --ignored --test-threads=1
    if ($LASTEXITCODE -ne 0) { throw "EQ callback acceptance failed; inspect $reportDirectory" }
} finally {
    $env:SUMI_TOOLBOX_CALLBACK_REPORT = $previousReport
}
```

`assert_no_alloc` 的 release 默认特性会禁用其断言，因此仅运行 release 测试不证明零分配；使用带正向对照的分配/释放观察器。普通测试通过、软件矩阵通过、真实设备通过和历史性能对照分别记录。性能工具的统一验证入口、采集分类与证据要求见 [性能工具说明](../tools/performance/README.md)、[Windows 原生采集说明](../tools/performance/native/README.md) 和 [质量规范](../.trellis/spec/backend/quality-guidelines.md#release-allocation-evidence)。
