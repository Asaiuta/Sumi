//! Measurement worker wiring; the service client stores no test transport state.
use super::Client;

pub(crate) fn start(
    client: &Client,
    directory: std::path::PathBuf,
) -> anyhow::Result<async_channel::Receiver<crate::actions::Action>> {
    let (actions, receiver) = async_channel::bounded(1);
    crate::native_probe::start(
        client.services.clone(),
        &client.workers,
        directory,
        actions,
        crate::native_probe::Metadata {
            state: client.state.clone(),
        },
    )?;
    Ok(receiver)
}
