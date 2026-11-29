use super::*;

impl SharedState {
    pub(crate) fn try_reserve_audio_resource(&self) -> Option<RetirementCredit> {
        RetirementCredit::try_reserve(
            &self.retired.callback_credits,
            CALLBACK_RETIREMENT_CAPACITY,
            false,
        )
    }

    fn try_reserve_owner_audio_resource(&self) -> Option<RetirementCredit> {
        self.try_reserve_audio_resource().or_else(|| {
            RetirementCredit::try_reserve(
                &self.retired.owner_credits,
                OWNER_RETIREMENT_ALLOWANCE,
                true,
            )
        })
    }

    /// Enqueue a resource with a credit acquired before its owning slot was
    /// detached. A successful reservation makes the matching fixed queue slot
    /// available; failure here means the accounting invariant was violated.
    pub(crate) fn retire_audio_resource(
        &self,
        credit: RetirementCredit,
        resource: RetiredAudioResource,
    ) {
        let entry = RetiredAudioEntry::new(resource, credit);
        let result = if entry._credit.is_owner_slot() {
            self.retired.owner_retired_resources.push(entry)
        } else {
            self.retired.retired_resources.push(entry)
        };
        if result.is_err() {
            std::process::abort();
        }
    }

    /// Replace the active callback-visible RT view. Owner capacity is reserved
    /// before the owner closure or slot mutation; pressure leaves the slot and
    /// closure-owned state untouched for a later retry.
    pub(crate) fn publish_windowed_session_rt(
        &self,
        rt: Option<Arc<super::super::streaming::rt_view::StreamingRtView>>,
    ) -> bool {
        self.publish_windowed_session_rt_with(rt, || {})
    }

    pub(crate) fn publish_windowed_session_rt_with(
        &self,
        rt: Option<Arc<super::super::streaming::rt_view::StreamingRtView>>,
        before_publish: impl FnOnce(),
    ) -> bool {
        let current = self.streaming.windowed_session_rt.load();
        let same_view = match (current.as_ref(), rt.as_ref()) {
            (Some(current), Some(next)) => Arc::ptr_eq(current, next),
            (None, None) => true,
            _ => false,
        };
        if same_view {
            let unchanged = self
                .streaming
                .windowed_session_rt
                .compare_and_swap(&*current, rt);
            let matches_expected = match (current.as_ref(), unchanged.as_ref()) {
                (Some(expected), Some(observed)) => Arc::ptr_eq(expected, observed),
                (None, None) => true,
                _ => false,
            };
            drop(unchanged);
            drop(current);
            if !matches_expected {
                return false;
            }
            before_publish();
            return true;
        }

        // The callback may publish after the load above, so the unconditional
        // exchange can still displace a view even if the observed slot was empty.
        let Some(credit) = self.try_reserve_owner_audio_resource() else {
            return false;
        };
        let next_identity = rt.as_ref().map(Arc::as_ptr);
        before_publish();
        let displaced = self.streaming.windowed_session_rt.swap(rt);
        match displaced {
            Some(displaced) if Some(Arc::as_ptr(&displaced)) != next_identity => {
                self.retire_audio_resource(
                    credit,
                    RetiredAudioResource::StreamingRtView(displaced),
                );
            }
            _ => drop(credit),
        }
        true
    }

    /// Replace the pending callback-visible RT view. Admission is reserved
    /// before the CAS; a callback winner leaves the owner closure untouched.
    pub(crate) fn publish_pending_windowed_session_rt_with(
        &self,
        rt: Option<Arc<super::super::streaming::rt_view::StreamingRtView>>,
        after_publish: impl FnOnce(),
    ) -> bool {
        let current = self.preload.windowed_pending_rt.load();
        let same_view = match (current.as_ref(), rt.as_ref()) {
            (Some(current), Some(next)) => Arc::ptr_eq(current, next),
            (None, None) => true,
            _ => false,
        };
        if same_view {
            let unchanged = self
                .preload
                .windowed_pending_rt
                .compare_and_swap(&*current, rt);
            let matches_expected = match (current.as_ref(), unchanged.as_ref()) {
                (Some(expected), Some(observed)) => Arc::ptr_eq(expected, observed),
                (None, None) => true,
                _ => false,
            };
            drop(unchanged);
            drop(current);
            if !matches_expected {
                return false;
            }
            after_publish();
            return true;
        }

        let credit = if current.is_some() {
            let Some(credit) = self.try_reserve_owner_audio_resource() else {
                return false;
            };
            Some(credit)
        } else {
            None
        };
        let next_identity = rt.as_ref().map(Arc::as_ptr);
        let displaced = self
            .preload
            .windowed_pending_rt
            .compare_and_swap(&*current, rt);
        let expected_matches = match (current.as_ref(), displaced.as_ref()) {
            (Some(expected), Some(observed)) => Arc::ptr_eq(expected, observed),
            (None, None) => true,
            _ => false,
        };
        if !expected_matches {
            drop(displaced);
            drop(credit);
            return false;
        }

        let displaced_arc = displaced.as_ref().cloned();
        drop(displaced);
        drop(current);
        if let Some(displaced) = displaced_arc {
            if Some(Arc::as_ptr(&displaced)) != next_identity {
                let Some(credit) = credit else {
                    std::process::abort();
                };
                self.retire_audio_resource(
                    credit,
                    RetiredAudioResource::StreamingRtView(displaced),
                );
            } else {
                drop(credit);
            }
        } else {
            drop(credit);
        }
        after_publish();
        true
    }

    /// Destroy retired resources off the callback. Each invocation processes at
    /// most the total fixed retirement capacity, even while producers are active.
    /// Duplicate RT-view entries are grouped before strong-count deferral.
    pub fn drain_retired_audio_resources(&self) {
        if self.retired.retired_resources.is_empty()
            && self.retired.owner_retired_resources.is_empty()
        {
            return;
        }

        let mut batch = Vec::with_capacity(RETIRED_AUDIO_RESOURCE_CAPACITY);
        let mut owner_first = false;
        for _ in 0..RETIRED_AUDIO_RESOURCE_CAPACITY {
            let entry = if owner_first {
                self.retired
                    .owner_retired_resources
                    .pop()
                    .or_else(|| self.retired.retired_resources.pop())
            } else {
                self.retired
                    .retired_resources
                    .pop()
                    .or_else(|| self.retired.owner_retired_resources.pop())
            };
            owner_first = !owner_first;
            let Some(entry) = entry else {
                break;
            };
            batch.push(entry);
        }

        batch.sort_unstable_by_key(|entry| match &entry.resource {
            RetiredAudioResource::StreamingRtView(rt) => (0u8, Arc::as_ptr(rt) as usize),
            _ => (1u8, 0usize),
        });

        let mut entries = batch.into_iter().peekable();
        while let Some(entry) = entries.next() {
            let RetiredAudioResource::StreamingRtView(rt) = &entry.resource else {
                drop(entry);
                continue;
            };
            let identity = Arc::as_ptr(rt) as usize;
            while entries.peek().is_some_and(|next| {
                matches!(
                    &next.resource,
                    RetiredAudioResource::StreamingRtView(next_rt)
                        if Arc::as_ptr(next_rt) as usize == identity
                )
            }) {
                drop(entries.next());
            }

            let keep = Arc::strong_count(rt) > 1;
            if keep {
                let result = if entry._credit.is_owner_slot() {
                    self.retired.owner_retired_resources.push(entry)
                } else {
                    self.retired.retired_resources.push(entry)
                };
                if result.is_err() {
                    std::process::abort();
                }
            } else {
                drop(entry);
            }
        }
    }

    /// Stop-time drain used only after all output callback producers have joined.
    /// External Arc owners may outlive this thread, but no realtime thread can
    /// perform their eventual final drop.
    pub(crate) fn drain_retired_audio_resources_after_quiescence(&self) {
        let mut owner_first = false;
        for _ in 0..RETIRED_AUDIO_RESOURCE_CAPACITY {
            let entry = if owner_first {
                self.retired
                    .owner_retired_resources
                    .pop()
                    .or_else(|| self.retired.retired_resources.pop())
            } else {
                self.retired
                    .retired_resources
                    .pop()
                    .or_else(|| self.retired.owner_retired_resources.pop())
            };
            owner_first = !owner_first;
            let Some(entry) = entry else {
                break;
            };
            drop(entry);
        }
    }
}
