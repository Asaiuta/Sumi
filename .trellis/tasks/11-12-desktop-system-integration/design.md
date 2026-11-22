# 桌面常驻与系统联动：技术设计

依据：`research/current-state.md`、`action-dispatcher.md`、`win32-approach.md`、`splayer-next-reference.md`
（2026-11-13，全部静态阅读；Win32/WinRT 行为凭文档记忆，标 [runtime] 的项见 `implement.md` 的验证门）。
路径前缀 `G` = `apps/desktop-gpui/src`。

## 1. 与 PRD 的偏差及处理

用户 2026-11-13 的要求是"涉及 UI 的对照 SPlayer-Next，尽可能一致"。PRD 与参考实现冲突处按参考实现走：

| PRD | 参考实现 | 本设计 |
|---|---|---|
| R4 三种关闭途径同一策略 | 只有标题栏关闭按钮按设置/弹窗；Alt+F4、任务栏关闭一律隐藏到托盘 | 同参考 |
| R4 隐藏/退出二选一 | `关闭按钮行为`（默认最小化到托盘）+ `记忆关闭选择`（默认关，每次弹窗） | 同参考 |
| R3 菜单含"显示" | 无"显示"项；首行歌名与左键单击承担显示；有喜欢、随机/循环子菜单 | 同参考，去掉 Lyne 没有的灵动岛、任务栏歌词 |
| R6 总开关 | 默认开，播放/上一首/下一首/音量有 Ctrl+Shift 默认全局键 | 同参考 |
| R8 三个按钮 | 四个，含喜欢 | 同参考 |
| R10 有界 joined shutdown | — | 本设计不新增线程，只有主线程上的释放；见 §8 |

参考实现的循环只有"列表/单曲"两态，Lyne 是 `Off/All/One` 加洗牌 `Off/On/Heartbeat`。
托盘子菜单按 Lyne 的真实模式列单选项（循环三项、随机三项），这是唯一有意偏离参考的地方。

参考的"任务栏封面预览"（悬停任务栏时以专辑封面作窗口预览）不在原 R8 内，用户 2026-11-13 决定纳入：
DWM iconic 表示（`DWMWA_FORCE_ICONIC_REPRESENTATION` / `DWMWA_HAS_ICONIC_BITMAP`），在同一个消息汇里应答
`WM_DWMSENDICONICTHUMBNAIL` / `WM_DWMSENDICONICLIVEPREVIEWBITMAP`；设置 `任务栏封面预览` 默认开，排在 P5 之后。

## 2. 结构

```text
G/actions.rs            动作枚举 + dispatch(action, &mut App) + App 级 Global（client、主窗口句柄、Shell/Player/Settings 弱引用）
G/platform/mod.rs       主窗口子类化的消息汇、Send 通道、生命周期（install / release）
G/platform/tray.rs      托盘图标与原生弹出菜单
G/platform/hotkeys.rs   RegisterHotKey、键名→VK 表、冲突探测
G/platform/smtc.rs      系统媒体控制
G/platform/taskbar.rs   缩略图按钮与进度
G/platform/instance.rs  单实例互斥量与唤醒消息
```

非 Windows 下 `platform` 编译为空实现。R9仍由本任务跟踪并阻塞归档，直到Linux/macOS构建与真机媒体控制验收环境可用；不得将其视为已转交或完成。

### 动作（R1）

- `shortcuts::Action`（15 个可绑定键，持久化键类型）保持不变。
- P1 的 `actions::Action`：`Shortcut(shortcuts::Action)`、`ShowWindow`、`DesktopLyricsSettings`。
  `Play`、`Pause`、`SeekTo(f64)`、`SetRepeat(RepeatMode)`、`SetShuffle(ShuffleMode)`、
  `ToggleLike`、`HideWindow`、`Quit` 随 P2/P3 的真实调用方加入，不提前保留未使用分支。
- 唯一入口 `actions::dispatch(action, cx: &mut App)`。`main.rs` 按键处理里的三路 match 和
  `PlayerView::shortcut` 的传输分支并入它；`G/player/shortcuts.rs` 删除。PlayerView 只公开
  `show_player(full, window, cx)` / `toggle_queue(window, cx)`，曲目存在性、焦点、队列状态仍由视图自己持有。
- 视图类动作由 dispatch 自己经主窗口句柄取 `&mut Window`。应用内按键已身处窗口更新之中，
  因此按键路径用 `cx.defer` 调 dispatch，所有来源走同一条路，不保留"已持有窗口"的第二入口。
  P1 静态核验已完成，实际延后调用与隐藏状态分别以 P1/P2 运行时证据为准。
- `desktop_lyrics::Controller` 目前自持 `client` / `main` / `shell`，改为读新的 App 级 Global，去掉重复持有。
- 切换类动作在服务通道内求值：`TogglePlay`、循环/随机轮换改为 `lyne-app` 控制通道上的相对命令，
  不再由 UI 从已渲染快照推导绝对值。这同时关闭 `engine-reliability-reverification` 条目 4 的 UI 侧缺口。
- P1 同步将播放器按钮与桌面歌词的播放控制接到此入口；移除客户端闲置的绝对命令和 UI 的 `next_wire()`。
  服务的绝对 `play/pause/repeat/shuffle` API 保留，后续系统控制按实际调用需要接入。
- 按键重复规则留在键盘来源；全局热键用 `MOD_NOREPEAT` 表达同一规则。

### 消息汇

- 在 GPUI 主窗口 HWND 上装一个子类过程（R8 的缩略图按钮点击只会发给主窗口，这个钩子不可避免）。
- 过程只做一件事：把消息翻译成 `actions::Action` 推入 `Send` 通道，不碰 GPUI 状态。
  通道由前台执行器上的一个任务排空并调用 `dispatch`。SMTC 的 WinRT 回调线程用同一通道。
- 不新建线程，不新建窗口。COM 已由 GPUI 在主线程初始化为 STA。
- 依赖：把已编入二进制的 `windows 0.62` 加为直接依赖，新启用 `Media`、`Storage_Streams`、`Win32_System_WinRT`。
  不引入 `tray-icon`、`global-hotkey`、`souvlaki`。

## 3. 关闭策略与隐藏（R4）

- 主窗口隐藏而不销毁：`ShowWindow(SW_HIDE)` / `SW_SHOW` + GPUI `activate_window()`，按现有
  "不持有 App/Window 借用时才做平台变更"规则从前台任务发起。
- 标题栏与全屏播放器的两个关闭按钮不再 `remove_window()`，改发 `HideWindow` / `Quit` 或弹关闭对话框。
- 系统关闭（`WM_CLOSE`）：注册 `on_window_should_close`，返回 `false` 并发 `HideWindow`；`Quit` 进行中放行。
- `Quit` 是唯一的退出路径：托盘"退出"、对话框"退出应用"。`cx.quit()` 的两处"主窗口关了就退出"逻辑随之删除，
  `QuitMode` 设为显式。
- 隐藏期间可见性相关的时钟与动画必须停止。GPUI 的可见性观察在原生 hide/show 下可能漏报（桌面歌词已有此怪癖），
  所以 `HideWindow` / `ShowWindow` 在 App 级 Global 上显式置位，供现有可见性门控读取，不依赖 `WM_SHOWWINDOW`。
- 输入基础库的caret/拖选循环不能只依赖主窗不渲染。固定vendor的gpui-base 0.9.1（发布包SHA保留），在真正窗口visibility/activation与input blur回调取消拖选自动滚动，保留文本/selection/undo；caret只在visible+active且input/Editor菜单逻辑focus时运行。对应回归与运行时验收待验证，不改Cargo registry副本。
- 设置：通用 → 系统配置，新增 `关闭按钮行为`（选择框）与 `记忆关闭选择`（开关），字符串与默认值同参考。
- 关闭对话框：宽 420，标题 `关闭窗口`，两个单选（`退出应用`、`最小化到托盘`），复选 `记住我的选择，不再询问`，
  按钮 `取消` / `确认`。`controls.rs` 目前没有单选控件，新增一个（18 px 圆、8 px 内点，尺寸见参考文档 §2）。

## 4. 托盘（R3）

- `Shell_NotifyIconW` v4；提示文字为当前歌名（超 20 字截断加 `...`），无曲目时为应用名。
- 左键：显示并激活主窗口。右键：独立 GPUI PopUp HWND 承接根菜单和子菜单，共享当前 typed snapshot/action。
  **2026-11-15 实测修正**：安装版 1.2.0 菜单为 `Chrome_WidgetWin_1` 圆角窗口，HMENU baseline 的功能通过不代表视觉一致；现实现已移除 HMENU/HBITMAP 所有权。
  浅色 surface 对照 `research/p2-reference-01/runtime-observations.md` 及04c/05/06：根184宽、子144宽、行28、padding12、radio蓝色；去掉两项歌词后根高344，保留本引擎三态后子高108。暗色surface仍是未验fallback。
  单一 typed WindowHandle 所有者；外部失活、Esc和动作均关闭。先关闭popup再App::defer分发动作，隐藏主窗保持隐藏。
  对原生 HWND 的样式、定位、显示和激活运行在释放App借用的前台executor；负坐标和DPI工作区独立计算。配对运行时视觉仍是门槛，不能用纯模型测试替代。
- 菜单顺序：歌名行（显示窗口）、喜欢切换 ‖ 上一曲、播放/暂停、下一曲 ‖ 随机子菜单、循环子菜单 ‖ 桌面歌词开关 ‖ 退出。
  每次弹出时按当前快照现建现毁，不常驻菜单对象。
- 菜单与缩略图按钮图标：从 SPlayer-Next `public/icons/{tray,thumbar}` 取同名 PNG 的明/暗两套放入 `assets`，
  `include_bytes!` 内嵌。图标用 `CreateIconFromResourceEx` 直接吃 PNG；菜单位图用已有的 `image` crate 解码一次后缓存。
- `TaskbarCreated` 到达时重新 `NIM_ADD`；退出时 `NIM_DELETE`。

## 5. 单实例（R5）

- `run()` 最前、`Runtime::launch()` 之前创建数据目录对应的 `Local` 命名互斥对象；已有实例时完成下面的定向唤醒后静默退出。
- 实现采用已打开目录的最终路径标识和稳定哈希；同一目录不同写法共用身份，不同数据目录隔离。
- rendezvous 使用版本化共享映射发布PID/HWND，并以ready event建立有界等待；第二实例校验真实窗口所属PID，定向 `SendMessageTimeout` 并要求通道入队ACK后退出。只向已验证PID授予前台权，不广播给无关窗口。
- 主实例 `Arc<Instance>` 伴随Runtime持有到shutdown/join完成，避免主窗口退出而服务仍写盘时提前放开新实例。

## 6. 系统媒体控制（R2）

- `ISystemMediaTransportControlsInterop::GetForWindow(主 HWND)`，不创建 `MediaPlayer`。
- 一个订阅 `updates::PLAYBACK` 的前台任务负责推送：曲目变化先发文字元数据，封面字节到达后带封面重发，
  用 `transport_revision` 丢弃过期封面。封面用 `SHCreateMemStream` + `CreateRandomAccessStreamOverStream` 同步喂入，
  不落盘、不经 HTTP。SMTC 是否接受这种包装流需运行时确认；不接受则退到后台线程上的 `InMemoryRandomAccessStream`。
- 时间线只在播放/暂停/seek/换曲时推送，播放中另加约 5 秒一次的粗粒度刷新，不逐 tick 推。
- 按钮：播放、暂停、停止（映射为暂停，同参考）、上一曲、下一曲；随机/循环/拖动请求映射到 `SetShuffle` / `SetRepeat` / `SeekTo`。
- 硬件媒体键经 SMTC 到达，不另注册热键。
- 设置 `系统媒体控制` 默认开，属应用级偏好（不进 `EngineSettings`）。"网络与服务"分类目前整体禁用，
  本任务只解锁其中这一行所在的分节。

## 7. 全局快捷键（R6）与缩略图按钮（R8）

- 模型：`Preferences` 增 `global_shortcuts: Bindings` 与 `global_enabled: bool`。`Bindings` 类型复用，
  只是默认表按作用域取；不改现有 `shortcuts` 的持久化形态。视图类动作在全局作用域无默认值且不可录入。
- 注册：`RegisterHotKey(主 HWND, id = 动作序号, 修饰键 | MOD_NOREPEAT, vk)`，快退/快进/音量不加 `MOD_NOREPEAT`。
  需要一张键名→虚拟键码的纯函数表（GPUI 的表是私有的），映射不到的记为"无效"。
- 冲突两层，同参考：录入确认时探测（注册再注销），失败不保存；启动与每次变更后全量注册并保留冲突列表，
  字段显示红框与悬停文案。录入全局键期间全部注销，结束后重注册。全局键必须带 Ctrl/Alt/Win。
- 设置页对齐参考：字段占位 `未绑定`、录入中 `请按下快捷键`、错误用红框 + toast、`全部恢复默认` 做成卡片并加确认弹窗、
  去掉页脚说明行、行内重置提示改 `恢复默认`。
- 缩略图按钮：收到 `TaskbarButtonCreated` 后 `ThumbBarAddButtons` 一次（上一曲、播放/暂停、下一曲、喜欢），
  状态变化走 `ThumbBarUpdateButtons`；该消息在隐藏再显示后重发时重新添加，不用轮询重试。
- 任务栏进度：播放为普通态、暂停为暂停态、停止/出错清除；仅在取整后的百分比变化时调用。设置 `任务栏播放进度` 默认开。

## 8. 退出（R10）

`cx.on_app_quit` 里按序在主线程释放：注销全部热键、`NIM_DELETE`、移除 SMTC 事件并 `SetIsEnabled(false)`、
移除子类过程、释放 COM 对象、关闭互斥量句柄。没有新线程可 join。现有 join 没有超时，这一点不在本任务内改。

## 9. 性能与内存

- 常驻新增：一个通道、一个 SMTC 会话、三四个 `HICON`、一份解码后的菜单位图缓存（16×16×约 12 张）。
- 隐藏到托盘后 UI 时钟停止，是本任务的 CPU 验收点；SMTC 与任务栏推送都按变化驱动而非按 tick。

## 10. 待运行时确认

GPUI 窗口更新重入的失败形态；`SetWindowSubclass` 在无 comctl32 v6 清单下可用（否则用 `GWLP_WNDPROC`）；
SMTC 接受包装流；`SW_HIDE`→`SW_SHOW` 后 `TaskbarButtonCreated` 重发；第二实例能把隐藏窗口带到前台；
无 AUMID 快捷方式时媒体浮层显示的应用名；物理 `Ctrl+,` 实际产生的键名（R7）。
