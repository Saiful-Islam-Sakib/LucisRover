use std::{sync::Arc, time::Duration};

#[derive(Clone)]
pub(crate) struct Wake(Arc<dyn Fn(Duration) + Send + Sync>);

impl Wake {
    pub(crate) fn new(notify: impl Fn(Duration) + Send + Sync + 'static) -> Self {
        Self(Arc::new(notify))
    }

    pub(crate) fn request(&self) {
        self.request_after(Duration::ZERO);
    }

    pub(crate) fn request_after(&self, delay: Duration) {
        (self.0)(delay);
    }
}
