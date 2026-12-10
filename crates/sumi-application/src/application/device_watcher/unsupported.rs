use std::sync::Arc;

pub(crate) struct DeviceWatcher;

impl DeviceWatcher {
    pub(crate) fn start(_callback: Arc<dyn Fn(bool) + Send + Sync>) -> Result<Self, String> {
        Err("native default-output notifications are not available on this platform".into())
    }
}
