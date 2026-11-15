use super::*;
use crate::controls::ActionButton;

enum Pending {
    Reset,
    Restore(Box<Preferences>),
}
pub(super) struct DataSettings {
    pending: Option<Pending>,
    task: Option<Task<()>>,
    focus: FocusHandle,
    restore_focus: Option<FocusHandle>,
}
impl DataSettings {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            pending: None,
            task: None,
            focus: cx.focus_handle(),
            restore_focus: None,
        }
    }
    fn confirm(&mut self, pending: Pending, window: &mut Window, cx: &mut Context<Self>) {
        self.pending = Some(pending);
        self.restore_focus = window.focused(cx);
        self.focus.focus(window, cx);
        cx.notify();
    }
    fn export(&mut self, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        let Ok(directory) = crate::runtime::data_directory() else {
            return;
        };
        let prompt = cx.prompt_for_new_path(&directory, Some("SPlayer-settings.json"));
        let preferences = cx.global::<Preferences>().clone();
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = async {
                let Some(path) = prompt.await?? else {
                    return Ok(false);
                };
                cx.background_executor()
                    .spawn(async move { preferences::backup::save(&path, preferences) })
                    .await?;
                anyhow::Ok(true)
            }
            .await;
            let _ = this.update(cx, |this, cx| {
                this.task = None;
                match result {
                    Ok(true) => crate::feedback::show("设置备份已保存", false, cx),
                    Ok(false) => {}
                    Err(error) => crate::feedback::show(format!("备份失败：{error:#}"), true, cx),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
    fn import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.task.is_some() {
            return;
        }
        let handle = window.window_handle();
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("选择设置备份".into()),
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = async {
                let Some(path) = prompt.await??.and_then(|mut paths| paths.pop()) else {
                    return Ok(None);
                };
                let preferences = cx
                    .background_executor()
                    .spawn(async move { preferences::backup::load(&path) })
                    .await?;
                anyhow::Ok(Some(preferences))
            }
            .await;
            let _ = handle.update(cx, |_, window, cx| {
                let _ = this.update(cx, |this, cx| {
                    this.task = None;
                    match result {
                        Ok(Some(preferences)) => {
                            this.confirm(Pending::Restore(Box::new(preferences)), window, cx)
                        }
                        Ok(None) => {}
                        Err(error) => {
                            crate::feedback::show(format!("恢复失败：{error:#}"), true, cx)
                        }
                    }
                    cx.notify();
                });
            });
        }));
        cx.notify();
    }
}
impl Render for DataSettings {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let owner = cx.entity().downgrade();
        crate::confirmation::Confirmation::new(
            "preference-confirm",
            self.pending.is_some(),
            if matches!(self.pending, Some(Pending::Restore(_))) {
                "恢复设置"
            } else {
                "重置设置"
            },
            "将替换当前的界面、歌词和快捷键设置，不影响歌单与本地音乐库。",
            self.focus.clone(),
            move |confirmed, window, cx| {
                let _ = owner.update(cx, |this, cx| {
                    if let Some(pending) = this.pending.take() {
                        if confirmed {
                            let next = match pending {
                                Pending::Reset => Preferences::default(),
                                Pending::Restore(p) => *p,
                            };
                            preferences::change(cx, |p| *p = next);
                            crate::feedback::show("设置已更新", false, cx);
                        }
                        if let Some(focus) = this.restore_focus.take() {
                            focus.focus(window, cx);
                        }
                        cx.notify();
                    }
                });
            },
        )
    }
}
impl SettingsView {
    pub(super) fn general(&self, window: &mut Window, cx: &mut Context<Self>) -> Vec<Section> {
        let data = self.data_settings.clone();
        let busy = data.read(cx).task.is_some();
        let export = data.clone();
        let import = data.clone();
        vec![
            self.section(
                "语言",
                [self.row(
                    "界面语言",
                    "应用的显示语言",
                    crate::select_field::SelectField::new("language", "界面语言", &["简体中文"], 0)
                        .disabled(true)
                        .scaled(self.scale),
                    cx,
                )],
                cx,
            ),
            self.section(
                "系统配置",
                [
                    self.row(
                        "记忆窗口状态",
                        "下次启动时恢复窗口的大小、位置和最大化状态",
                        crate::controls::toggle_scaled(
                            "remember-window-state",
                            "记忆窗口状态",
                            cx.global::<Preferences>().remember_window_state,
                            self.scale,
                            window,
                            cx,
                        )
                        .on_change(|value, _, window, cx| {
                            preferences::change(cx, |p| p.remember_window_state = value);
                            if value {
                                crate::window_state::WindowState::capture(window, cx);
                            }
                        }),
                        cx,
                    ),
                    self.row(
                        "关闭按钮行为",
                        "点击标题栏关闭按钮时执行的操作",
                        crate::select_field::SelectField::new(
                            "close-action",
                            "关闭按钮行为",
                            &preferences::CloseAction::LABELS,
                            cx.global::<Preferences>().close_action.index(),
                        )
                        .scaled(self.scale)
                        .on_change(|index, _, cx| {
                            preferences::change(cx, |p| {
                                p.close_action = preferences::CloseAction::ALL[index]
                            });
                        }),
                        cx,
                    ),
                    self.row(
                        "记忆关闭选择",
                        "关闭此项后，每次点击关闭都会弹窗询问",
                        crate::controls::toggle_scaled(
                            "remember-close-choice",
                            "记忆关闭选择",
                            cx.global::<Preferences>().remember_close_choice,
                            self.scale,
                            window,
                            cx,
                        )
                        .on_change(|value, _, _, cx| {
                            preferences::change(cx, |p| p.remember_close_choice = value);
                        }),
                        cx,
                    ),
                ],
                cx,
            ),
            self.section(
                "备份与重置",
                [
                    self.row(
                        "备份设置",
                        "将界面、歌词和快捷键设置导出为备份文件",
                        ActionButton::labeled("export-preferences", "备份", "", 32.)
                            .scaled(self.scale)
                            .disabled(busy)
                            .on_click(move |_, _, cx| {
                                export.update(cx, |data, cx| data.export(cx))
                            }),
                        cx,
                    ),
                    self.row(
                        "恢复设置",
                        "从备份文件导入设置项，将覆盖当前设置",
                        ActionButton::labeled("import-preferences", "恢复", "", 32.)
                            .scaled(self.scale)
                            .disabled(busy)
                            .on_click(move |_, window, cx| {
                                import.update(cx, |data, cx| data.import(window, cx))
                            }),
                        cx,
                    ),
                    self.row(
                        "重置设置",
                        "恢复默认界面、歌词和快捷键设置，不影响音乐库",
                        ActionButton::labeled("reset-preferences", "重置", "", 32.)
                            .scaled(self.scale)
                            .disabled(busy)
                            .solid(0xef4444, 0xef4444)
                            .fill(0.1)
                            .hover_fill(0.16)
                            .on_click(move |_, window, cx| {
                                data.update(cx, |data, cx| data.confirm(Pending::Reset, window, cx))
                            }),
                        cx,
                    ),
                ],
                cx,
            ),
        ]
    }
}
