# 桌面常驻与系统联动：执行计划

每一阶段结束都能编译、能运行、可单独回滚。视觉结论以 Lyne 与 SPlayer-Next 两边的运行时截图为准。

## 通用验证命令

```bash
cargo fmt --all -- --check
cargo clippy -p lyne-desktop-gpui -p lyne-app --all-targets -- -D warnings
cargo test -p lyne-desktop-gpui -p lyne-app
```

## P1 动作分发器（R1）

- [x] 验证 GPUI 在窗口更新内重入 `update` 的行为，定下按键路径用 `cx.defer`。
  **结论：不需要重入，问题不存在。** `App::defer(fn(&mut App))` 是本项目既有形状
  （`desktop_lyrics/mod.rs:58`）；`AnyWindowHandle::update(cx, |AnyView, &mut Window, &mut App|)`
  直接给出窗口；子视图方法从外层捕获 `window` 传入即可（`desktop_lyrics/mod.rs:114`，现存可编译代码）。
  因此按键路径可以 defer 后仍拿到窗口，设计里"不保留第二个入口"的目标可达成。
  详见 `research/p1-gpui-dispatch-verification.md`，含两条遗留未验证项。
- [x] `lyne-app` 控制通道增加相对传输命令（切换播放、循环轮换、随机轮换）。
- [x] 新建 `actions.rs`：枚举、App 级 Global、`dispatch`；`main.rs` 按键处理改为调用它。
- [x] 删除 `player/shortcuts.rs`；`desktop_lyrics::Controller` 改读 Global。
- [x] 测试：动作→命令映射的单测；现有 `shortcuts.rs` 绑定测试不变。
- [x] 播放器按钮与桌面歌词传输按钮共用 dispatcher；删除客户端闲置绝对命令和 UI `next_wire()`。
- [x] 工作区测试、全目标/全特性严格 Clippy、桌面 release 检查及真实输出集成通过（2026-11-14）。
- 门：15 个应用内快捷键行为与改前一致（运行时逐个过一遍）。
  **2026-11-14：P1 消息泵路径 15/15 通过**（10 项服务状态/窗口存在性 + 5 项逐张截图审核）。
  保留旧构建复核五类视图动作与 overlay 日志，结果一致；进程均正常退出。
  记录见 `research/p1-validation.md`、`research/p1-native-review.json`。
  此结果不替代 R7/P4 的物理键、系统截获与失焦矩阵，也不替代 P2 的隐藏窗口验证。

## P2 消息汇、关闭策略、托盘、单实例（R3 R4 R5）

- [x] `platform/mod.rs`：子类过程、通道、`install` / `release`；`windows 0.62` 直接依赖。
- [x] 隐藏/显示与显式可见性标志；有界运行确认隐藏后歌词、进度、动画渲染计数平坦。
- [x] 两个关闭按钮与 `on_window_should_close` 接入；`Quit` 成为唯一退出路径。
- [x] 偏好项与设置页两行；单选控件；关闭对话框。
- [x] 图标/提示/左键、GPUI popup、`TaskbarCreated`、退出移除；图标资源入库。HMENU仅为历史功能证据。
- [x] `instance.rs`：目录身份互斥与有界唤醒确认。
- [x] 数据目录哈希、菜单模型与导航/放置测试；输入依赖249项、追加slider取消21项通过；最终集成686项串行通过（并行压力测试49/50失败仍保留）。
- [x] 主窗Hide取消GPUI active drag、释放pointer；底层slider静默取消，迟到Move/Up与新手势回归通过。
- [x] 关闭框5项、设置/系统关闭/重启5项、完整播放器X/lease/退出3项分别通过；原冻结构建归属明确。
- [x] 新popup九项实际行为通过；34张图在原审图超时后独立完成审阅并核验SHA，原十门运行保持failed。
- [x] Cookie真实120行拖选中隐藏、owned异窗释放、第二实例恢复、五秒稳定、无refocus撤销重做及popup Quit 5/5通过；修复同层Dialog的原生a11y重复ID，两行app改动且主动激活Windows a11y复验。
- [x] 2026-11-18 `p2-final-20261118-02` 实机确认隐藏播放/第二实例恢复、重复隐藏恢复几何、定向 `TaskbarCreated` 图标重建 3 项通过。
- [ ] 同轮托盘歌词切换与托盘退出未获得结果：采集器只等待 owned `#32768` HMENU 窗口，当前实现是 GPUI popup；超时后 harness 强制结束。此结果既非通过也非产品失败。历史 GPUI popup 专项证据保留，但最新候选构建仍待用正确采集路径确认；P2整体未关闭。
- [ ] popup hover与DPI/深色、release性能矩阵；Explorer/物理输入和精确隐藏边界等真机条件单独记账。见`research/p2-validation.md`。
- 门（运行时）：关闭按钮按设置/弹窗；Alt+F4 与任务栏关闭隐藏到托盘；托盘恢复；重启 explorer 后图标重现；
  第二次启动只唤醒；退出后无残留图标与进程；隐藏态 CPU 截图；关闭对话框、设置行、托盘菜单的对照截图；
  隐藏后重开窗口几何不变。

## P3 系统媒体控制（R2）

- [x] `smtc.rs`：创建、按钮与请求事件、元数据、封面、状态、时间线、开关；代码提交 `6ff6d2d`。
- [x] 设置页"系统媒体控制"一行。
- [x] 测试：播放快照→SMTC 字段、按钮→动作的纯映射单测；过期封面丢弃。
- [x] 2026-11-17 修正 PlayerView 对共享封面 Arc 的破坏性读取；桌面139通过/1忽略、设备集成1、严格Clippy、fmt及native-probe构建通过。实际Windows回读继续记录于 `research/p3-validation-20261117.md`。
- [x] 2026-11-17 完善：开关代次拒绝过期回调、关闭时清空 Windows 保留封面、系统 Play/Pause 取消在线准备；复用动作/通道，不新增线程或轮询。
- [x] 最终隔离提交：133/133 测试（含真实输出与 HWND/COM）、fmt、严格 Clippy、native-probe 构建通过；Windows 23 断言/49 快照、22 回执/21 PNG 哈希核对、正常退出 0。见 `research/p3-completion-20261117.md`。
- [x] 2026-11-18补充SMTC实机回读：标准传输16项与快速切换4项快照符合预期；禁用后Windows会话列表为空，重新启用后暂停曲目、封面哈希恢复；无封面样本回读`thumbnail=null`。证据见`research/p3-native-20261118-07/transport/`与`research/p3-native-20261118-08/transport/001-NoArtStartup.json`。两轮清理均未证明正常Quit：run 07采集器因owned窗口成为前台而退出1，run 08由harness abort；不替代P3最终退出、物理媒体键及浮层视觉门。
- [ ] 物理媒体键、系统浮层主题/DPI视觉与精确切歌时序压力矩阵仍待验收；顺序系统请求不替代这些门。
- 门（运行时）：媒体浮层的标题/歌手/专辑/封面/进度与应用一致；浮层按钮与硬件媒体键可控；
  快速切歌不出现上一首的封面；关闭开关后浮层消失。

## P4 全局快捷键（R6）与应用内收尾（R7）

- [x] 偏好：`global_shortcuts`、`global_enabled` 及默认表；旧文档保持默认，导入时拒绝跨作用域冲突。
- [x] `hotkeys.rs`：键名→VK、注册/注销、探测、冲突列表；复用主 HWND 与有界前台通道，无新增窗口或线程。
- [x] 设置页代码：全局列录入、总开关、红框/悬停错误、恢复默认卡片与确认弹窗；运行时对照仍由下方门负责。
- [ ] R7：物理 `Ctrl+,` 的键名实测并修正；失焦后的按键兜底；`Ctrl+Esc` 默认值保留与否写明结论。
- [x] 测试：VK 表、同作用域重复、跨作用域重复、导入文档归一化；2026-11-18 真实 HWND 注册/占用/探测/注销回归通过，旧代次和错误组合被拒，重注册清除排队旧消息，保留无关消息，Drop 后释放占用。
- [x] 热键观察器只保留开关与全局绑定表，无关偏好变更不克隆整份 Preferences 或重注册；关闭/录入期间不构建无用的注册表。
- 门（运行时）：失焦时全局键生效；被其他程序占用时字段红框与文案正确；录入期间不触发；
  视图类动作全局列为 `—`；设置页对照截图。

## P5 任务栏（R8）

- [x] `taskbar.rs`：上一曲/播放暂停/下一曲/喜欢四个缩略图按钮，按播放/喜欢状态更新；播放/暂停进度态与百分比；设置页"任务栏播放进度"。定向 release 测试 3/3；桌面 release 套件 152 通过/2 忽略；严格 release Clippy 通过。URL 曲目已加载状态有回归覆盖。
- [ ] 门（运行时）：按钮可用且随播放/喜欢状态变化；隐藏再显示后按钮仍在；暂停态进度样式；对照截图。

## P6 任务栏封面预览（用户 2026-11-13 追加）

- [x] DWM iconic 缩略图与实时预览位图，封面变化时失效重取；设置页"任务栏封面预览"。使用共享 Artwork 快照，后台限边解码，校验当前 media_id/revision，原生 owner 有界持有 GDI 位图。
- [x] 隐藏 owned HWND 的 DWM 消息探针：缩略图与 live preview 都成功提交位图，进程正常退出；见 `research/p6-validation-20261118.md`。
- [ ] 门（Explorer 运行时）：悬停任务栏显示当前封面；关闭设置后恢复系统默认预览；配对截图。

## 收尾

- [x] 同步 `apps/desktop-gpui/reference/coverage.json`；整体保持 partial，Explorer 与其他物理/视觉验收仍开放。
- [x] 更新 `.trellis/spec/frontend/gpui-native.md`：补充 DWM 预览位图的身份、缓存、解码和失效契约。
- [x] 回写 `11-12-playback-toolbox` 依赖状态；其隐藏到托盘后的计时验收已有有界运行证据，见该任务 `implement.md` §收尾。
- [ ] R9阻塞：非Windows媒体控制仍由本任务跟踪；Linux/macOS构建及真机验收环境未具备。`11-12-cross-platform-distribution-and-updates`仍处于planning，用户未批准转交或激活，不能据此解除本任务归档阻塞。

## 回滚点

P1 可独立保留。P2–P5 各自是 `platform/` 下一个文件加一处接线，按阶段回退。
