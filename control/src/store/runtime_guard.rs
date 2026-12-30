    use std::sync::atomic::Ordering;

    pub fn note(store: &super::Store) {
        if !super::store_thread::marked() && tokio::task::try_id().is_some() {
            store.runtime_thread_calls.fetch_add(1, Ordering::Relaxed);
        }
    }
