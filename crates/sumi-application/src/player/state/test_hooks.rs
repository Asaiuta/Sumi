use super::*;

impl SharedState {
    #[cfg(test)]
    pub(crate) fn set_before_publish(
        &self,

        point: PublishPoint,

        hook: impl FnOnce() + Send + 'static,
    ) {
        self.before_publish_hooks
            .lock()
            .push((point, Box::new(hook)));
    }

    #[cfg(test)]
    pub(crate) fn before_publish(&self, point: PublishPoint) {
        let hook = {
            let mut hooks = self.before_publish_hooks.lock();

            hooks
                .iter()
                .position(|(registered, _)| *registered == point)
                .map(|index| hooks.swap_remove(index).1)
        };

        if let Some(hook) = hook {
            hook();
        }
    }
}
