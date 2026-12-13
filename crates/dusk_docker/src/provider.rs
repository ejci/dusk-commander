//! The Docker backends as one `dusk_vfs::BackendProvider`, registered with `Vfs::set_docker`.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use dusk_vfs::{BackendProvider, DockerKind, FileSystem, IndexProgress, VfsUri};

use crate::client::Engines;
use crate::container_fs::ContainerFs;
use crate::image_fs::{ImageCache, ImageFs};
use crate::volume_fs::{VolumeFs, VolumeHandle};

/// Open file systems, by kind, engine and object.
type OpenKey = (DockerKind, String, String);

pub struct DockerBackends {
    engines: Arc<Engines>,
    images: Arc<ImageCache>,
    open: Mutex<HashMap<OpenKey, Arc<dyn FileSystem>>>,
}

impl DockerBackends {
    /// `scratch` holds exported images, up to `scratch_limit` bytes (shared setting with
    /// archives).
    pub fn new(engines: Arc<Engines>, scratch: PathBuf, scratch_limit: u64) -> Arc<Self> {
        Arc::new(Self {
            images: ImageCache::new(engines.clone(), scratch, scratch_limit),
            engines,
            open: Mutex::default(),
        })
    }

    pub fn engines(&self) -> &Arc<Engines> {
        &self.engines
    }

    pub fn set_scratch_limit(&self, bytes: u64) {
        self.images.set_limit(bytes);
    }

    /// Progress of exporting the image a location is in.
    pub fn progress(&self, uri: &VfsUri) -> Option<IndexProgress> {
        match uri.docker_object()? {
            (DockerKind::Image, engine, image) => self.images.progress(engine, image),
            _ => None,
        }
    }

    /// Drops cached file systems for an object (after it was removed or restarted).
    pub fn forget(&self, engine: &str, object: &str) {
        self.open.lock().unwrap().retain(|(_, e, o), _| !(e == engine && o == object));
    }
}

impl BackendProvider for DockerBackends {
    fn backend(&self, uri: &VfsUri) -> Arc<dyn FileSystem> {
        let VfsUri::Docker { kind, engine, object, .. } = uri else {
            unreachable!("DockerBackends only serves Docker locations")
        };
        let key = (*kind, engine.clone(), object.clone());
        let mut open = self.open.lock().unwrap();
        if let Some(fs) = open.get(&key) {
            return fs.clone();
        }
        let fs: Arc<dyn FileSystem> = match kind {
            DockerKind::Container => ContainerFs::lazy(self.engines.clone(), engine, object),
            DockerKind::Image => ImageFs::new(self.images.clone(), engine, object),
            DockerKind::Volume => Arc::new(VolumeHandle(VolumeFs::new(self.engines.clone(), engine, object))),
        };
        open.insert(key, fs.clone());
        fs
    }

    fn progress(&self, uri: &VfsUri) -> Option<IndexProgress> {
        DockerBackends::progress(self, uri)
    }
}
