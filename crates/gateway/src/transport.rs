//! Type-erased protorpc transport used by gateway clients.

use std::sync::Arc;

use protorpc::{
    result::IoResult,
    transport::{IOStream, Transport},
};

/// Cloneable transport handle shared by gateway clients and services.
#[derive(Clone)]
pub struct NodeTransport {
    inner: Arc<dyn Transport>,
}

impl NodeTransport {
    /// Erases one concrete transport implementation.
    pub fn new<T>(transport: T) -> Self
    where
        T: Transport + 'static,
    {
        Self {
            inner: Arc::new(transport),
        }
    }
}

#[protorpc::async_trait]
impl Transport for NodeTransport {
    async fn create_stream(&self, id: u128) -> IoResult<IOStream> {
        self.inner.create_stream(id).await
    }
}
