use super::*;
use crate::application::test_support::playback_test_state;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

#[test]
fn comment_source_defaults_follow_provider_identity() {
    assert_eq!(
        CommentSource::for_track(Some(TrackId::Ncm(1))),
        CommentSource::Netease
    );
    assert_eq!(
        CommentSource::for_track(Some(TrackId::Qq(*b"001qvvgF38HVc4"))),
        CommentSource::QqMusic
    );
    assert_eq!(
        CommentSource::for_track(Some(TrackId::Kugou([1; 16]))),
        CommentSource::Kugou
    );
    assert_eq!(CommentSource::for_track(None), CommentSource::Netease);
}

#[tokio::test]
async fn anonymous_comment_pages_do_not_enter_the_ncm_account_lane() {
    let (state, directory) = playback_test_state("anonymous-comments");
    let services = AppServices::from_state(&state);
    state.control.close();
    for source in [CommentSource::QqMusic, CommentSource::Kugou] {
        state.online.account_revision.fetch_add(1, Ordering::AcqRel);
        let request =
            CommentsRequest::for_metadata_from(source, String::new(), None, CommentKind::Hot, 0);
        let page = services
            .comments()
            .page(request, Cancellation::default())
            .unwrap()
            .result()
            .await
            .unwrap();
        assert_eq!(page, CommentPage::default());
    }
    let result = services
        .comments()
        .page(
            CommentsRequest::for_song(TrackId::Ncm(1), CommentKind::Hot, 0),
            Cancellation::default(),
        )
        .unwrap()
        .result()
        .await;
    assert!(matches!(result, Err(AppError::Closing)));
    state.online.jobs.drain().await.unwrap();
    state.control.drain().unwrap();
    drop(services);
    drop(state);
    std::fs::remove_dir_all(directory).unwrap();
}

struct Dropped(Arc<AtomicBool>);
impl Drop for Dropped {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Release);
    }
}

#[tokio::test]
async fn cancelling_comments_drops_the_inflight_request_before_replying() {
    let (state, directory) = playback_test_state("cancel-comments");
    let services = AppServices::from_state(&state);
    let cancel = Cancellation::default();
    let dropped = Arc::new(AtomicBool::new(false));
    let observed = dropped.clone();
    let (started, receive) = tokio::sync::oneshot::channel();
    let ticket = services
        .comments()
        .start(cancel.clone(), move |_| async move {
            let _drop = Dropped(observed);
            started.send(()).unwrap();
            std::future::pending::<Result<CommentPage, AppError>>().await
        })
        .unwrap();
    receive.await.unwrap();
    cancel.cancel();
    assert!(matches!(ticket.result().await, Err(AppError::Cancelled)));
    assert!(dropped.load(Ordering::Acquire));
    state.online.jobs.drain().await.unwrap();
    state.control.drain().unwrap();
    drop(services);
    drop(state);
    std::fs::remove_dir_all(directory).unwrap();
}

#[tokio::test]
async fn completion_checks_cancellation_shutdown_and_the_absolute_deadline() {
    let closing = Cancellation::default();
    let cancel = Cancellation::default();
    let result = run_request(&closing, &cancel, Instant::now() + REQUEST_TIMEOUT, async {
        cancel.cancel();
        Ok(())
    })
    .await;
    assert!(matches!(result, Err(AppError::Cancelled)));

    let cancel = Cancellation::default();
    let result = run_request(&closing, &cancel, Instant::now() + REQUEST_TIMEOUT, async {
        closing.cancel();
        Ok(())
    })
    .await;
    assert!(matches!(result, Err(AppError::Cancelled)));

    let closing = Cancellation::default();
    let result = run_request(
        &closing,
        &cancel,
        Instant::now(),
        std::future::pending::<Result<(), AppError>>(),
    )
    .await;
    assert!(matches!(result, Err(AppError::Timeout(_))));
}
