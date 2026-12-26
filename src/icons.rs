//! Page-oriented cache: at most one batch in flight, and no thread while idle.
mod windows_icon;
use cpui::{Bitmap, Waker};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

// 96 x 32 x 32 x 4 = 384 KiB of resident pixel data, apart from CPUI's own copies.
const LIMIT: usize = 96;
type Batch = Vec<(PathBuf, Option<Bitmap>)>;

#[derive(Default)]
pub struct Icons {
    // Most recent entry first. None is a cached miss, not an outstanding request.
    ready: VecDeque<(PathBuf, Option<Bitmap>)>,
    pending: Option<Receiver<Batch>>,
    disabled: bool,
}

impl Icons {
    pub fn get(&self, path: &Path) -> Option<&Bitmap> {
        self.ready.iter().find(|(key, _)| key == path)?.1.as_ref()
    }

    /// A failed worker must not permanently prevent the library from requesting icons again when
    /// it is opened. Discovery refresh already replaces the cache; this covers reopening a loaded
    /// catalog after a transient icon-thread failure without requiring a manual refresh.
    pub fn recover_if_disabled(&mut self) {
        if self.disabled {
            *self = Self::default();
        }
    }

    pub fn pending(&self) -> bool {
        self.pending.is_some()
    }

    fn insert(&mut self, path: PathBuf, image: Option<Bitmap>) {
        if let Some(index) = self.ready.iter().position(|(key, _)| *key == path) {
            self.ready.remove(index);
        }
        self.ready.push_front((path, image));
        self.ready.truncate(LIMIT);
    }

    // Called only on a real list change. Discard the old batch so late results cannot
    // be associated with a removed and re-added path. Retry failed lookups after edits.
    pub fn retain(&mut self, keep: impl Fn(&Path) -> bool) {
        self.pending = None;
        self.ready
            .retain(|(path, image)| image.is_some() && keep(path));
    }

    pub fn finish(&mut self) {
        let Some(rx) = self.pending.as_ref() else {
            return;
        };
        match rx.try_recv() {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => self.disabled = true,
            Ok(batch) => {
                for (path, image) in batch {
                    self.insert(path, image);
                }
            }
        }
        self.pending = None;
    }

    pub fn request<'a>(&mut self, paths: impl Iterator<Item = &'a Path>, waker: Waker) {
        if self.disabled || self.pending.is_some() {
            return;
        }
        let mut missing = Vec::new();
        for path in paths {
            if let Some(index) = self.ready.iter().position(|(key, _)| key == path) {
                if let Some(pair) = self.ready.remove(index) {
                    self.ready.push_front(pair);
                }
            } else if !missing.iter().any(|key: &PathBuf| key == path) {
                missing.push(path.to_owned());
            }
        }
        if missing.is_empty() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let task = thread::Builder::new()
            .name("app-icons".into())
            .spawn(move || {
                let batch = missing
                    .into_iter()
                    .map(|path| {
                        let image = windows_icon::extract(&path);
                        (path, image)
                    })
                    .collect();
                if tx.send(batch).is_ok() {
                    waker.wake();
                }
            });
        if task.is_ok() {
            self.pending = Some(rx);
        } else {
            self.disabled = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::Target;
    #[test]
    fn loads_visible_icons_once_and_caches_failure() {
        let path = Target::Explorer.path().unwrap();
        let absent = path.with_file_name("winlaunchr-absent-349810.exe");
        let mut cache = Icons::default();
        let (notify, signal) = mpsc::channel();
        let wake = Waker::new(move || {
            let _ = notify.send(());
        });
        let page = [path.as_path(), absent.as_path(), path.as_path()];
        cache.request(page.into_iter(), wake.clone());
        assert!(cache.get(&path).is_none());
        cache.request(page.into_iter(), wake.clone());
        signal
            .recv_timeout(std::time::Duration::from_secs(8))
            .unwrap();
        cache.finish();
        assert_eq!(cache.get(&path).unwrap().size(), (32, 32));
        assert!(cache.get(&absent).is_none());
        assert_eq!(cache.ready.len(), 2);
        cache.request(page.into_iter(), wake);
        assert!(cache.pending.is_none());
        cache.retain(|key| key != path);
        assert!(cache.ready.is_empty());
    }
    #[test]
    fn bound_evicts_cold_paths_not_recent_ones() {
        let mut cache = Icons::default();
        for n in 0..LIMIT {
            cache.insert(n.to_string().into(), None);
        }
        cache.request([Path::new("0")].into_iter(), Waker::new(|| {}));
        cache.insert("next".into(), None);
        assert_eq!(cache.ready.len(), LIMIT);
        assert!(cache.ready.iter().any(|(p, _)| p == Path::new("0")));
        assert!(!cache.ready.iter().any(|(p, _)| p == Path::new("1")));
    }
    #[test]
    fn changes_discard_stale_results() {
        let (tx, rx) = mpsc::channel();
        let mut cache = Icons {
            pending: Some(rx),
            ..Icons::default()
        };
        tx.send(vec![("old".into(), None)]).unwrap();
        cache.retain(|_| false);
        cache.finish();
        assert!(cache.ready.is_empty());
    }
}
