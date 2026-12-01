use super::*;

impl LibraryView {
    pub(super) fn refresh_library(&mut self, cx: &mut Context<Self>) {
        if self.refresh.is_some() {
            return;
        }
        let app = self.client.services.clone();
        let work = cx.background_executor().spawn(async move {
            use sumi_application::application::analysis::{
                library::LibraryScanMode, tasks::TaskKind,
            };
            let mut changes = app.subscribe()?;
            let roots = app.library().roots()?.result().await?;
            let mut ids = Vec::new();
            let mut failures = Vec::new();
            for root in roots {
                match async {
                    app.analysis()
                        .rescan_library(root.root_id, LibraryScanMode::Incremental)?
                        .result()
                        .await
                }
                .await
                {
                    Ok(task) => ids.push(task.task_id),
                    Err(error) => failures.push(format!("{}: {error}", root.display_name)),
                }
            }
            while !ids.is_empty() {
                let mut pending = Vec::new();
                for id in ids {
                    let task = app
                        .analysis()
                        .task(id, TaskKind::LibraryScan)?
                        .result()
                        .await?;
                    if !task.status.is_terminal() {
                        pending.push(id);
                    } else if let Some(error) = task.error {
                        failures.push(error);
                    }
                }
                ids = pending;
                if !ids.is_empty() {
                    changes.changed().await?;
                }
            }
            Ok::<_, sumi_application::application::AppError>(failures)
        });
        self.refresh = Some(cx.spawn(async move |this, cx| {
            let result = work.await;
            let _ = this.update(cx, |this, cx| {
                this.refresh = None;
                this.client.send(Command::Library);
                match result {
                    Ok(errors) if errors.is_empty() => {
                        crate::feedback::show(crate::tm!("library.library_refreshed"), false, cx)
                    }
                    Ok(errors) => crate::feedback::show(errors.join("\n"), true, cx),
                    Err(error) => crate::feedback::show(crate::i18n::error(&error), true, cx),
                }
                cx.notify();
            });
        }));
        cx.notify();
    }
}
