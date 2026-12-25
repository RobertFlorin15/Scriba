use std::sync::Arc;

use scriba_core::{
    BoxFuture, DirStats, DirStream, GraphSnapshot, ScribaUri, VfsEntry, VfsError, VfsProvider,
    WatchStream,
};

/// Routes URI schemes to the fastest matching [`VfsProvider`].
///
/// Local `file://` URIs always hit the zero-GLib `LocalFsProvider` fast-path;
/// remote/virtual schemes dispatch to registered fallback providers (e.g.
/// `GvfsProvider` in Phase 3).
pub struct CompositeVfsRouter {
    providers: Vec<Arc<dyn VfsProvider>>,
}

impl CompositeVfsRouter {
    pub fn new(local: Arc<dyn VfsProvider>) -> Self {
        Self {
            providers: vec![local],
        }
    }

    pub fn register_provider(&mut self, provider: Arc<dyn VfsProvider>) {
        self.providers.push(provider);
    }

    fn resolve(&self, uri: &ScribaUri) -> Option<&Arc<dyn VfsProvider>> {
        let scheme = uri.scheme();
        self.providers.iter().find(|p| p.supports_scheme(scheme))
    }
}

impl VfsProvider for CompositeVfsRouter {
    fn supports_scheme(&self, scheme: &str) -> bool {
        self.providers.iter().any(|p| p.supports_scheme(scheme))
    }

    fn read_dir(&self, uri: &ScribaUri) -> DirStream {
        match self.resolve(uri) {
            Some(provider) => provider.read_dir(uri),
            None => {
                let (tx, rx) = async_channel::bounded(1);
                let _ = tx.try_send(Err(VfsError::UnsupportedScheme(uri.scheme().into())));
                rx
            }
        }
    }

    fn stat(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<VfsEntry, VfsError>> {
        match self.resolve(uri) {
            Some(provider) => provider.stat(uri),
            None => {
                let scheme = uri.scheme().to_string();
                Box::pin(async move { Err(VfsError::UnsupportedScheme(scheme)) })
            }
        }
    }

    fn create_dir(&self, uri: &ScribaUri, recursive: bool) -> BoxFuture<'_, Result<(), VfsError>> {
        match self.resolve(uri) {
            Some(provider) => provider.create_dir(uri, recursive),
            None => {
                let scheme = uri.scheme().to_string();
                Box::pin(async move { Err(VfsError::UnsupportedScheme(scheme)) })
            }
        }
    }

    fn create_file(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<(), VfsError>> {
        match self.resolve(uri) {
            Some(provider) => provider.create_file(uri),
            None => {
                let scheme = uri.scheme().to_string();
                Box::pin(async move { Err(VfsError::UnsupportedScheme(scheme)) })
            }
        }
    }

    fn rename(&self, from: &ScribaUri, to: &ScribaUri) -> BoxFuture<'_, Result<(), VfsError>> {
        if from.scheme() != to.scheme() {
            let msg = format!(
                "cross-scheme rename not supported yet ({} -> {})",
                from.scheme(),
                to.scheme()
            );
            return Box::pin(async move { Err(VfsError::Other(msg)) });
        }
        match self.resolve(from) {
            Some(provider) => provider.rename(from, to),
            None => {
                let scheme = from.scheme().to_string();
                Box::pin(async move { Err(VfsError::UnsupportedScheme(scheme)) })
            }
        }
    }

    fn delete_permanent(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<(), VfsError>> {
        match self.resolve(uri) {
            Some(provider) => provider.delete_permanent(uri),
            None => {
                let scheme = uri.scheme().to_string();
                Box::pin(async move { Err(VfsError::UnsupportedScheme(scheme)) })
            }
        }
    }

    fn watch(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<WatchStream, VfsError>> {
        match self.resolve(uri) {
            Some(provider) => provider.watch(uri),
            None => {
                let scheme = uri.scheme().to_string();
                Box::pin(async move { Err(VfsError::UnsupportedScheme(scheme)) })
            }
        }
    }

    fn read_preview(
        &self,
        uri: &ScribaUri,
        max_bytes: usize,
    ) -> BoxFuture<'_, Result<Vec<u8>, VfsError>> {
        match self.resolve(uri) {
            Some(provider) => provider.read_preview(uri, max_bytes),
            None => {
                let scheme = uri.scheme().to_string();
                Box::pin(async move { Err(VfsError::UnsupportedScheme(scheme)) })
            }
        }
    }

    fn search_recursive(
        &self,
        root_uri: &ScribaUri,
        query: &str,
        show_hidden: bool,
    ) -> DirStream {
        match self.resolve(root_uri) {
            Some(provider) => provider.search_recursive(root_uri, query, show_hidden),
            None => {
                let (_tx, rx) = async_channel::bounded(1);
                rx
            }
        }
    }

    fn scan_graph(
        &self,
        root_uri: &ScribaUri,
        max_depth: usize,
        max_nodes: usize,
        show_hidden: bool,
        include_files: bool,
    ) -> BoxFuture<'_, Result<Option<GraphSnapshot>, VfsError>> {
        match self.resolve(root_uri) {
            Some(provider) => {
                provider.scan_graph(root_uri, max_depth, max_nodes, show_hidden, include_files)
            }
            None => Box::pin(async { Ok(None) }),
        }
    }

    fn set_permissions(
        &self,
        uri: &ScribaUri,
        unix_mode: u32,
    ) -> BoxFuture<'_, Result<(), VfsError>> {
        match self.resolve(uri) {
            Some(provider) => provider.set_permissions(uri, unix_mode),
            None => {
                let scheme = uri.scheme().to_string();
                Box::pin(async move { Err(VfsError::UnsupportedScheme(scheme)) })
            }
        }
    }

    fn dir_stats(&self, uri: &ScribaUri) -> BoxFuture<'_, Result<DirStats, VfsError>> {
        match self.resolve(uri) {
            Some(provider) => provider.dir_stats(uri),
            None => Box::pin(async { Ok(DirStats::default()) }),
        }
    }
}
