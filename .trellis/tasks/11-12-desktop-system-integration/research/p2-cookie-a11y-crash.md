# Cookie 恢复后的无障碍节点冲突

## 失败与分类

`p2-cookie-01` 使用先前通过构建的冻结 debug/native-probe EXE。05/06截图经主代理逐张复核：选中文字从0002..0005滚到0022..0026，证明真实多行控件有自动滚动；WM_CLOSE隐藏、主线程capture=0、owned helper上释放、第二实例exit0均有记录。恢复后首个截图报`DeleteDC failed`，但这不是整轮仅属采集环境故障的依据。

同轮`child/stderr.log`明确记录`Accessibility activated`、`Duplicate a11y node id: #17720162825929250962`、`panic in a function that cannot unwind`。主进程PID4768 exit3221226505（0xC0000409），非强杀。helper/second均exit0，cleanup_errors为空，托盘已消失。这是产品进程abort；首轮保持failed，恢复稳定性/历史/正常Quit没有完成。`partial-review.json`保存两帧SHA和有限结论。

## 确定性来源与两行修复

AccountView在同一无ID父容器下同时绘制二维码与手动输入两个Dialog，原来都用默认layer=0。vendor Dialog的内层host虽有`("dialog-host", layer)`，但外层`FocusTrapContainer::id()`最终返回`dialog-{layer}`；role及a11y属性委托内层。GPUI以祖先ID路径+该leaf生成GlobalElementId hash，直接作为AccessKit NodeId。因此同帧两个`dialog-0`必定重名。FocusTrapManager的同key注册也会互相覆盖。A11yNodeBuilder每帧清空seen_ids，不是旧帧积累。

修复仅`apps/desktop-gpui/src/account/view.rs`两行：manual `.layer(1,true)`，QR `.layer(0,!self.manual)`。分离a11y/焦点范围ID与绘制优先级，manual打开时QR不是顶层backdrop。topmost不表示禁用所有下层键盘事件。没有改vendor第五文件、registry、全局a11y开关或断言。未取到完整运行时ID路径，故不声称已将日志中的具体hash数值反解。

## 验证为何必须走Windows

GPUI 0.3.12 TestWindow继承空a11y_init，active_flag初始false。普通gpui::test画两个Dialog不保证执行AccessKit节点构建；vendor accessible-name测试的Observed snapshots只是属性采样。新增同构断言不能代替这次生产崩溃复验。

Windows backend的WM_GETOBJECT经AccessKit adapter接受UiaRootObjectId(-25)，调用request_initial_tree。GPUI callback记录`Accessibility activated`、置active_flag并通过channel请求refresh。Cookie runner现在在02-manual截图前给owned HWND发送有界SendMessageTimeoutW(0x003D,0,-25,SMTO_ABORTIFHUNG,2000ms)。要求stderr实际出现激活日志，并持续验证所有后续帧/键盘/恢复和正常退出。消息成功或provider LRESULT本身不等于树已成功构建。

## 复验记录

两行修复fmt与严格Clippy通过（job pwsh-4610e7f4a45e41c7）；随后链接因D盘free=0、PDB LNK1318 LIMIT失败（exit101）。这是构建环境问题，不计构建通过。核对target路径并`cargo clean -p lyne-desktop-gpui`后可用空间约4.0GB；同feature图重建成功（pwsh-8f55280edf484aa2 exit0）。02轮在fixture前台准备因AttachThreadInput error5/SetForegroundWindow失败而终止，未进入验收；03轮完整通过5/5（pwsh-fc87cfd3ceef43b8 exit0）：native activation日志成立、两层Dialog持续正常绘制、120行真实输入/拖选/隐藏/恢复/五秒稳定/UndoRedo及正常Quit均通过。主进程/辅助/second退出0，无强杀或应急输入恢复。12张最终帧逐张复核SHA绑定。首轮失败永不改写为pass。

独立静态审查：子代理a11y-crash-review只读验证了Dialog→FocusTrapContainer→GlobalElementId→A11yNodeBuilder及Windows WM_GETOBJECT完整调用链。截图结论由主代理直接审图提供。
