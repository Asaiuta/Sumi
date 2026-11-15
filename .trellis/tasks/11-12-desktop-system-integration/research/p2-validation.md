# P2 原生生命周期：验证记录（2026-11-15）

状态：**P2 主体及真实Cookie拖选有界验收通过；滑块取消与双Dialog无障碍冲突已修复验证，作为独立阶段交付。整任务未归档，物理输入/性能及后续系统集成仍open**。P1 已独立提交 `31637bb`。
本记录区分历史 HMENU 构建、新 GPUI popup 的实际行为和后补视觉审阅，以及输入依赖回归与尚未执行的真机条件。

## 已执行检查（HMENU 功能基线）

- `cargo check -p lyne-desktop-gpui --tests` 通过。
- `cargo clippy -p lyne-desktop-gpui -p lyne-app --all-targets --features native-probe -- -D warnings` 通过。
- `cargo fmt --all -- --check` 通过。
- `cargo test -p lyne-desktop-gpui -p lyne-app --features native-probe` 通过：lyne-app 566 passed / 1 ignored，desktop 117 passed / 1 ignored；doc tests 0。
- `cargo build -p lyne-desktop-gpui --features native-probe` 成功，最终托盘 fallback 文本变更后重新构建才运行。
- 上述证据只覆盖当时源代码；随后 GPUI popup 替换必须重新编译、检查和运行验收，不继承 HMENU 结论。

执行来源：本会话 managed jobs `pwsh-3e76f483a1394d87`（严格 Clippy/build）、`pwsh-9f6d194a8664412b`（最后重建；随后启动采集因 bundled Python 缺 psutil 在 import 前失败）、`pwsh-6ad80097d9504de9`（fmt/tests）。
采集改用已有 `F:/Python/python.exe`，已验证 psutil 7.2.2、pywin32、Pillow 可用；未安装或更改环境依赖。

## 独立 P2 原生运行

最终本阶段结果：`p2-native-02/result.json` 为 `passed_bounded_p2_checks`，5/5 通过。
执行 EXE 冻结于该目录 `bin/lyne-desktop-gpui.exe`，SHA-256：
`e55f4a7b6ff918f7ce6f9fd761d8cc75f72087a059aa0efb0fd4c18085c54f06`。
脚本与公共采集器副本、数据目录、静音音频、截图及 stdout/stderr 均保留在该目录。

| 检查 | 结果及范围 |
|---|---|
| 隐藏播放 | 先验证可见状态确有渲染，再连续两次 WM_CLOSE；隐藏 5 秒各渲染计数不增加，播放帧/时钟/真实输出回调继续 |
| 第二实例 | 使用同一数据目录、无 probe 参数启动第二进程；第二进程 code 0 退出，第一窗口恢复到前台且几何一致 |
| 重复隐藏恢复 | 再次双 WM_CLOSE 与第二启动，客户区仍 1280×800 / DPI96，窗口矩形不变 |
| 桌面歌词 | 从真实 #32768 HMENU 读取菜单和子菜单，实际键盘高亮后执行开启/关闭，owned overlay HWND 创建并消失 |
| 图标重建和退出 | 删除仅自有 HWND/uID=1 的图标，定向 TaskbarCreated 后重建；真实菜单 Quit 后 code 0，无 owned 窗口，图标查询失败 |

`p2-native-01` 的前三类运行证据并不全部失败：前两项在隐藏、播放、恢复与几何断言均通过后，因即时 PrintWindow 抓到尚未出图的窗口而失败；后三项通过。没有为得到通过而修改生产代码。采集器改为最多观察 3 秒首帧，不发送点击、resize 或强制重绘；超时仍失败并另存前台桌面诊断图。第二轮实际恢复首帧为 184.6ms / 181.4ms，均已视检，重试理由是首帧异步，而非放宽恢复行为。

第二轮 debug 整进程 CPU 观测：隐藏播放约 44.03% 单核等效；隐藏暂停约 2.08%，两段渲染计数均平坦。它们不是 release 预算验收，也不是 UI 与 DSP 的线程级归因，不能据此声称“隐藏 CPU 为零”。生成的静音 PCM 只能证明输出在推进，不能替代引擎听感、独占模式、热插拔等真机验收。

第一轮 overlay 关闭出现一条 `invalid HWND / 0x80070578`（P1 baseline 已有相关症状）；第二轮日志没有 ERROR/WARN/panic。单次不复现不能宣称根因已修复，继续保留边界。

## 安装版参考与视觉修正

权威参考为 `F:/Splayer-Next/SPlayer-Next.exe` 1.2.0，SHA-256：
`9e8168719b533c0a7940ba0e68c15071ec279ee97cf5051ef7750a0a36e1cb17`。
详见 `p2-reference-01/runtime-observations.md`、`summary-manifest.json` 及实际截图。

- 关闭框 420×230、紧凑 radio 行，默认“最小化到托盘”选中、“记住我的选择”关闭；已据图调整本次布局和文案。
- 系统配置为“关闭按钮行为”与“记忆关闭选择”两行；默认值同上。
- 参考随机子菜单只有随机/顺序，循环只有列表/单曲。Lyne 保留三种真实服务模式、去除尚不存在的灵动岛与任务栏歌词，是既有 design 明示差异。
- **实际参考根菜单和子菜单均为 Chrome_WidgetWin_1，非 #32768。** 原“HMENU 即视觉一致”假设已从 design 撤回。HMENU 历史截图与参考的圆角、行距、字体/radio 有差异；新 GPUI popup 的实际图审阅记录见下，不追认 HMENU 为视觉一致。
- 参考额外 Hide/remember 自动试验失败，不能归因产品，未作为持久化证据；最后实际选择“退出应用”并确认，owned PID37348 code0、无残留窗口、未强杀。两个控制器已自然结束并收取日志。

## 关闭弹窗真实点击验收

`p2-close-ui-01/result.json` 为 `passed_close_ui_checks`，五项全部通过，实际输入严格限定 owned HWND/PID。
首次截图 SHA256 `661fd2f48c496aa1826d3ba4ef7114b36a603df9251019865ef6312fe448ec66` 已由主代理视检，
坐标和 Hide/off 状态通过哈希绑定的 `layout-review.json` 才放行后续输入。

1. 默认弹窗 Cancel 后偏好不变。
2. 选择 Quit + 勾 remember 再 Cancel，不落盘；再次打开回到 Hide/off。
3. 未记忆确认 Hide，第二实例恢复后仍显示默认弹窗。
4. 记忆 Hide 确认后，`close_action=hide`、`remember_close_choice=true` 明确落盘；恢复后的自定义 X 无需再次确认即可隐藏。
5. 从真实菜单退出，所有自有主/次进程正常退出、无强杀。

实测本应用框 `(430,285,420,230)`，同参考图。标题、说明、两行 radio、记忆 checkbox、Cancel/Confirm 的位置均经实际截图确认；未声称不同背景内容的全图像素一致。此运行验证 hide/restore 间持久化，不代替完整主进程重启。

`p2-settings-close-ui-01` 在 fixture 初始化的 SetForegroundWindow 被 OS 策略拒绝，未运行任何设置断言；最后 owned cleanup 记录 forced。它是采集环境失败，不是设置/关闭策略的产品失败，必须修复 fixture-only 聚焦再重跑；不能给产品恢复检查增加强制聚焦来掩盖失败。

## 设置、系统手势与完整主进程重启

`p2-settings-close-ui-05/result.json` 为 `passed_settings_close_checks`，5/5通过。
五份review均绑定本次实际截图sha。按真实齿轮→全局设置→常规设置打开，选择
Quit/remember，再验证 Alt+F4 与 SC_CLOSE 仍隐藏；两次第二实例均正常唤醒。
自定义标题栏X使主PID39692正常退出0，同data启动新主PID38760及独立HWND/托盘，
设置中仍是Quit/remember。05/11两个控件像素块差值均0.0，偏好序列化明确quit/true。
新主通过真实托盘Quit正常退出0；所有主/次进程terminated_by_harness=false，
cleanup_errors=[]，图标清理后不存在。此证据只归属前述冻结HMENU二进制，未冒充新popup构建。

02轮未通过Ctrl+,导航，03轮错误把快捷菜单当作设置页，04轮点击后没有捕获到菜单；
各轮均拒绝review并中止后续断言，保留cleanup与强杀事实。05未改输入/期望，复验通过；
并行构建可能影响04时序，但本次没有证明其因果，不能写成根因已修。
实际设置两行与安装版03参考的文字、宽度、控件位置一致；两者滚动位置不同，不主张整图一致。

## 新popup与依赖补丁的独立检查

新popup首次构建成功，但`p2-popup-01`第一检查失败：窗口未保持前台。
日志中WindowId(2v1)已销毁后才收到activation/a11y回调，owned cleanup最终需强杀。
根因已从GPUI Pre Windows 0.3.12源码确认：WM_ACTIVATE把激活回调排到executor，
同一task内GPUI cached active仍false。旧实现native show成功后立即依据false销毁了popup。
修复用native成功arm，再以只读native foreground过滤过期inactive回调；typedWindowId防旧任务
误关新窗。没有sleep/timer补丁。修后静态检查、实际行为和后补视觉审阅结果见下。

vendored gpui-base已接入根patch，发布包哈希和许可证均保留，未改Cargo registry。
独立测试首轮因漏`test-support`在5处E0433失败，属测试命令配置错误。
加feature后新增5项生命周期测试全部通过。扩大到input::state::tests后226/228通过：
两条旧caret测试没有激活TestWindow；补真实activation前提又揭露原on_focus二次start覆盖
pause300ms定时的问题（原registry同样无条件start）。修复将生命周期resume做成幂等，
显式focus仍重置idle；原300/400ms断言不变。第三轮全部通过：input-state 228、BlinkCursor 20、Markdown 1，共249项，零失败/ignored。结果保留在`p2-input-{module,blink,markdown}-03.log`，job `pwsh-8d94de1878594d3e` exit0。发布包全部228文件仍在，无额外/缺失文件；SHA审计只有state、blink_cursor、text_view三处已记录差异。

当前集成构建已通过fmt、严格Clippy、lyne-app 566 passed/1 ignored、desktop 120 passed/1 ignored，doc tests0；`native-probe` EXE构建成功。managed job `pwsh-31008616487e4e41` exit0。ignored实际设备测试保持明确未验，不以此归档设备任务。它覆盖popup异步激活修复与最终三文件vendor补丁，真实新popup复测在此构建之后进行。

## 新 popup 实际行为与后补审图

`p2-popup-02/result.json`的九项实际行为全部通过：根/子菜单Escape/Left/重开，播放/暂停/前后曲，喜欢两态，随机和循环各三态，隐藏主窗下歌词显隐及菜单重开，标题恢复主窗，独立owned进程激活使菜单关闭，再次重开与Quit清理。主进程与激活辅助进程均exit0、无强杀，图标和owned窗口清理正常。

第十项审图门在300秒内未收到完整review，故原始结果仍为`failed_popup_checks`，没有改写。随后两位审阅者分别逐张查看20张root图与14张模式图，所有PNG SHA均匹配请求，实际高亮、喜欢图标、radio和root文案34/34符合。独立只读脚本`p2-popup-review-audit.py`核对九项结果、超时类别、正常退出和全部图/审阅哈希；成功输出保留为`p2-popup-02/review-audit.json`。这是九项运行通过+后补34张视觉确认，不称原十门采集全通。

主代理将新root与shuffle图和安装版`04c-tray-root-native.png`、`05-tray-shuffle-submenu.png`对照：184px根宽、28px行距、12px圆角、分隔线、图标和子菜单布局对应；删除两个未实现入口、保留三态以及播放状态/标题不同均为已记录设计差异。此次只覆盖96DPI浅色实际图，未扩称其它DPI/深色或全图像素一致。

## 完整播放器 X 独立窄验收

`p2-settings-close-ui-06`在选择Quit前被Windows拒绝foreground，立即停止，未建立完整播放器前提；该失败保留。复验采用独立fresh data fixture预置合法Quit/remember，不把设置写入当作本次目标。

`p2-fullplayer-close-01/result.json`为`passed_full_player_close_checks`，3/3通过：SHA绑定视检完整播放器及实际X后点击，主进程exit0；同data新primary取得lease并创建独立probe/HWND/托盘；实际HMENU Quit再次exit0。无owned窗口/图标残留或强杀。它明确使用原冻结HMENU二进制，仅验证完整播放器X和lease释放；设置UI与持久化引用05证据，新popup引用02独立证据。

## 最终差分审查新增问题

原生句柄/单实例/popup/退出审查未发现提交阻断问题。输入与可见性审查发现：`ValueSlider`隐藏时仅清应用层`dragging`，底层`SliderState.dragging`和GPUI active drag未同步取消，恢复后的迟到MouseUp可能提交Seek/Volume。原有249项输入依赖与九项popup运行未覆盖这一滑块手势，因此不撤销原通过项，但P2提交暂停，须补真正取消路径及迟到Release回归。当前修复限定slider依赖与应用取消接线，不用合成MouseUp或更换输入实体掩盖。

## 滑块取消修复与最终快照检查

主窗Hide先`stop_active_drag`、`release_pointer`，再blur及关闭可见性门；`ValueSlider`可见性、inactive及隐藏render路径静默清理底层`SliderState`的鼠标/触摸瞬态。没有合成MouseUp或过滤合法Release。新增鼠标回归先建立track/thumb的真实GPUI drag，取消/隐藏/恢复后先无按钮Move、再迟到Up，均不提交旧交互；新手势仍产生一次Release。触摸回归验证旧Moved/Ended不再生效。

首轮slider模块20/21：触摸测试尚未建立拖动便失败。临时诊断证明测试块布局把触摸hitbox排在y=40，而轨道y=0..40、起点(40,20)；fixture改成应用实际使用的居中flex布局，删除诊断，未更改生产触摸逻辑或降低断言。第二轮21/21通过，零ignored，job `pwsh-af03fa97a7ce4995`，日志`p2-slider-tests-02.log`。发布包审计仍228文件、无缺失/额外文件，第四处源码delta为slider；前三处输入源码未变化。

当前fmt和严格Clippy通过（job `pwsh-e6158144ed964243`）。该job的并行应用测试565 passed/1 failed/1 ignored：既有`rapid_loads_stops_and_cancels_do_not_deadlock`接纳49次、低于50断言，先panic再导致等待者Disconnected，非60秒等待超时。P2未改该测试或引擎源码。保留失败事实，不宣称已经修复调度敏感性。

使用同一二包native-probe依赖图，单独原断言1/1通过（0.17s），随后`--test-threads=1`全量lyne-app 566 passed/1 ignored、desktop 120 passed/1 ignored、doc tests0；日志`p2-app-stress-recheck-02.log`、`p2-app-final-tests.log`，job `pwsh-f014c7ab06c54c08`。未改变测试门槛或生产代码。单包诊断命令曾触发不同feature图重编译，已主动停止，未计为测试结果。串行通过不抹掉原并行失败；压力测试调度敏感性属于独立后续项。随后当前native-probe EXE构建成功，同job exit0，作为新Cookie输入运行的二进制来源。

## Cookie真实输入与原生无障碍回归

首轮`p2-cookie-01`真实编号滚动成立，但restore后a11y激活触发同层Dialog重复NodeId，主进程abort；原始result/child stderr与partial-review保留failed。修复为AccountView的manual layer1、QR layer0且manual打开时非顶层，两行app改动。根因与test-platform盲区详见`p2-cookie-a11y-crash.md`。

修复后fmt/严格Clippy通过（job `pwsh-4610e7f4a45e41c7`），该次链接满盘PDB失败不计成功；仅清理本项目桌面可重建产物后build成功（`pwsh-8f55280edf484aa2` exit0）。`p2-cookie-02`在fixture前台准备阶段AttachThreadInput error5、SetForegroundWindow失败，0项验收、主进程owned强杀；保留该环境前提失败，未改产品迎合。新目录03一次重试正常。

`p2-cookie-03/result.json`为`passed_bounded_cookie_drag_checks`，5/5通过，job `pwsh-fc87cfd3ceef43b8` exit0。runner在真实手动输入框上通过有界WM_GETOBJECT(-25)激活native a11y，并要求激活日志后帧/进程持续正常。输入120行编号，无真实Cookie、clipboard或Login提交；匿名QR请求由本地拒绝代理处理，不宣称零尝试。

实际截图及事件证据：held拖选从0002..0006推进到0016..0020；未先发MouseUp，WM_CLOSE隐藏后主线程capture=0，在owned helper上释放，再由第二实例正常退出并恢复原主窗口/几何/前台。恢复六帧均为选中0023..0026、部分0027，五个间隔采样区域差值均0，最后采样5.088s。末次拖选截图到真正隐藏有inflight scroll窗口，故不宣称隐藏边界精确offset/选区方向不变。Ctrl+Home/Z/Y无refocus点击：原99990001→0001→99990001，Undo像素均差28.326，Redo为0。实际GPUI popup Exit高亮配对主进程exit0、所有owned窗口及托盘消失；helper/second亦正常退出，无强杀/应急MouseUp/cleanup error。

主代理审查05/06/07-0/08/09/10/Exit图，独立子代理逐张审查全部六张07恢复图，12张最终图SHA与gate匹配。`11-final.review.json`明确记录离散帧、可见区域与inflight边界限制。该项是当前debug/native-probe真实Windows控件验收，不代表release性能、精确隐藏期任务计数或整个a11y体系已完成。

## 明确保持 open

1. 新popup鼠标hover/物理托盘命中、其它DPI/屏幕边缘/深色配对矩阵；当前只验96DPI键盘和实际浅色图。
2. Cookie精确隐藏边界offset/选区方向与完整可访问性矩阵；本轮仅关闭真实可见拖选/恢复稳定性/键盘历史的有界证据缺口。
3. 真实Explorer重启（定向重建消息不是替代）、release性能矩阵、极早期启动关闭及系统失焦边界。
4. 引擎独立设备/听感任务继续按既有记录跟踪；不以本阶段单测或静音输出归档。
