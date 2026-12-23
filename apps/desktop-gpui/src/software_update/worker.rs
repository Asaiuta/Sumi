//! One application-owned queue serializes update storage and network work.
use super::{
    Channel, Installer, SUPPORTED, Status, check,
    installer::{self, VerifiedInstaller},
};
use anyhow::{Context, Result};
use sumi_application::application::AppServices;
use tokio::sync::{mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;

#[derive(Clone)]
pub(crate) struct Updater(mpsc::Sender<Request>);

enum Request {
    Check(Channel, oneshot::Sender<Result<Status>>),
    Download(
        Installer,
        watch::Sender<u64>,
        oneshot::Sender<Result<VerifiedInstaller>>,
    ),
}

impl Updater {
    pub(crate) fn start(
        services: AppServices,
        workers: &crate::workers::Workers,
        directory: std::path::PathBuf,
    ) -> Self {
        let (sender, mut requests) = mpsc::channel(1);
        if SUPPORTED {
            let closing = CancellationToken::new();
            let stop = closing.clone();
            workers.on_shutdown(move || stop.cancel());
            workers.spawn_task(async move {
                installer::clean_stale(&directory, super::RELEASE_VERSION).await;
                loop {
                    let request = tokio::select! {
                        biased;
                        _ = closing.cancelled() => break,
                        request = requests.recv() => match request { Some(r) => r, None => break },
                    };
                    let client = services.network().updater_client();
                    match request {
                        Request::Check(channel, reply) => {
                            respond(reply, &closing, async { check(channel, client?).await }).await;
                        }
                        Request::Download(asset, progress, reply) => {
                            respond(reply, &closing, async {
                                installer::download(&asset, client?, &directory, progress).await
                            })
                            .await;
                        }
                    }
                }
            });
        }
        Self(sender)
    }

    async fn request<T>(
        &self,
        make: impl FnOnce(oneshot::Sender<Result<T>>) -> Request,
    ) -> Result<T> {
        let (send, receive) = oneshot::channel();
        self.0
            .send(make(send))
            .await
            .map_err(|_| anyhow::anyhow!("update worker stopped"))?;
        receive.await.context("update worker stopped")?
    }

    pub(super) async fn check(&self, channel: Channel) -> Result<Status> {
        self.request(|reply| Request::Check(channel, reply)).await
    }

    pub(super) async fn download(
        &self,
        asset: Installer,
        progress: watch::Sender<u64>,
    ) -> Result<VerifiedInstaller> {
        self.request(|reply| Request::Download(asset, progress, reply))
            .await
    }
}

// The dialog owns the receipt. Dropping it interrupts the in-flight request,
// including a pending redirect, response headers, or read of the next body chunk.
async fn respond<T>(
    mut reply: oneshot::Sender<Result<T>>,
    closing: &CancellationToken,
    operation: impl Future<Output = Result<T>>,
) {
    tokio::select! {
        biased;
        _ = closing.cancelled() => {},
        _ = reply.closed() => {},
        result = operation => { let _ = reply.send(result); },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn closing_dialog_drops_pending_io_and_allows_the_next_request() {
        let closing = CancellationToken::new();
        let (reply, receipt) = oneshot::channel::<Result<()>>();
        let (entered, ready) = oneshot::channel();
        let (next, result) = oneshot::channel();
        let worker = tokio::spawn(async move {
            respond(reply, &closing, async {
                entered.send(()).unwrap();
                std::future::pending().await
            })
            .await;
            respond(next, &closing, async { Ok(42) }).await;
        });
        ready.await.unwrap();
        drop(receipt);
        assert_eq!(
            tokio::time::timeout(std::time::Duration::from_secs(1), result)
                .await
                .unwrap()
                .unwrap()
                .unwrap(),
            42
        );
        worker.await.unwrap();
    }
}
