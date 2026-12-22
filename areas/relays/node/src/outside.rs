//! Hears a relay or its layout written outside Ahjo, by an editor or a git pull, so
//! the lists show it as they show Ahjo's own writes, and an open relay is
//! read again when its own file changed.
//!
//! Only the file system's events wake it. A relay file may be a symlink, as
//! a project that keeps its relays in its own repository links them: the
//! folder each link's file stands in is watched too, for that file alone.
use ahjo_relay_engine::Store;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher, event::ModifyKind};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::sync::{broadcast, mpsc};

/// How long a burst (a temporary file, its rename, the next file of a pull)
/// has to be over before the pages hear of it once.
const SETTLE: Duration = Duration::from_millis(150);

/// The watch, until dropped.
pub struct Watch(tokio::task::JoinHandle<()>);

impl Drop for Watch {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// What the watcher's thread and the task that follows the links share.
#[derive(Default)]
struct Heard {
    /// The files the relay files link to.
    targets: BTreeSet<PathBuf>,
    /// Folders put there, taken away or renamed since the links were last
    /// followed: a watch on one may have gone with the folder it was set on.
    replaced: BTreeSet<PathBuf>,
}

/// Sends on `changes` whenever a file of `store`'s relays or layout folder,
/// or one a relay file links to, changes on disk. Ahjo's own writes are heard too, and tell the
/// pages a second time what they show already.
pub fn watch(store: &Store, changes: broadcast::Sender<()>) -> notify::Result<Watch> {
    let folder = store.root().join("relays");
    let layouts = store.root().join("layout");
    for folder in [&folder, &layouts] {
        std::fs::create_dir_all(folder).map_err(notify::Error::io)?;
    }
    // One pending wake is enough: the listing reads the files as they are.
    let (tx, mut rx) = mpsc::channel::<()>(1);
    let heard = Arc::new(Mutex::new(Heard::default()));
    let (here, laid, hearing) = (folder.clone(), layouts.clone(), heard.clone());
    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        let wakes = match event {
            // Reading the files is an event too: only a change wakes it.
            Ok(event) if event.kind.is_access() => false,
            Ok(event) => {
                let is_put = matches!(
                    event.kind,
                    EventKind::Create(_)
                        | EventKind::Remove(_)
                        | EventKind::Modify(ModifyKind::Name(_))
                );
                let mut heard = hearing.lock().unwrap_or_else(PoisonError::into_inner);
                let mut wakes = event.need_rescan();
                for path in &event.paths {
                    let is_above = *path == here
                        || *path == laid
                        || (heard.targets.iter())
                            .any(|file| file != path && file.starts_with(path));
                    if is_above && is_put {
                        heard.replaced.insert(path.clone());
                    }
                    wakes |= path.parent() == Some(&here)
                        || path.parent() == Some(&laid)
                        || heard.targets.contains(path)
                        || (is_above && is_put);
                }
                wakes
            }
            // Events may have been lost: read the files again.
            Err(_) => true,
        };
        if wakes {
            let _ = tx.try_send(());
        }
    })?;
    watcher.watch(&folder, RecursiveMode::NonRecursive)?;
    watcher.watch(&layouts, RecursiveMode::NonRecursive)?;
    // A watch goes with its folder: the one above hears a new one put there.
    watcher.watch(store.root(), RecursiveMode::NonRecursive)?;
    let mut beside = BTreeSet::new();
    follow(&mut watcher, &folder, &heard, &mut beside);
    Ok(Watch(tokio::spawn(async move {
        while rx.recv().await.is_some() {
            while let Ok(Some(())) = tokio::time::timeout(SETTLE, rx.recv()).await {}
            follow(&mut watcher, &folder, &heard, &mut beside);
            let _ = changes.send(());
        }
    })))
}

/// The file a link leads to, even one not there yet, as a branch checked out
/// later brings it.
fn target(mut path: PathBuf) -> Option<PathBuf> {
    // A chain longer than this is a circle.
    for _ in 0..16 {
        let folder = path.parent()?;
        let folder = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_owned());
        path = folder.join(path.file_name()?);
        match std::fs::read_link(&path) {
            Ok(next) => path = folder.join(next),
            Err(_) => return Some(path),
        }
    }
    None
}

/// Watches the folders the relay files now link into, and no others; where
/// one is not there, the nearest above it that is, which hears it come.
fn follow(
    watcher: &mut RecommendedWatcher,
    folder: &Path,
    heard: &Mutex<Heard>,
    beside: &mut BTreeSet<PathBuf>,
) {
    let replaced = std::mem::take(
        &mut heard
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .replaced,
    );
    for dir in replaced {
        if dir == folder || dir == folder.with_file_name("layout") {
            let _ = watcher.unwatch(&dir);
            // While there is none, its return is heard from above.
            let _ = watcher.watch(&dir, RecursiveMode::NonRecursive);
        } else if beside.remove(&dir) {
            let _ = watcher.unwatch(&dir);
        }
    }
    let targets: BTreeSet<PathBuf> = std::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_symlink()))
        .filter_map(|entry| target(entry.path()))
        .collect();
    let wanted: BTreeSet<PathBuf> = targets
        .iter()
        .filter_map(|target| target.ancestors().skip(1).find(|dir| dir.is_dir()))
        .filter(|dir| *dir != folder && Some(*dir) != folder.parent())
        .map(Path::to_owned)
        .collect();
    heard.lock().unwrap_or_else(PoisonError::into_inner).targets = targets;
    for gone in beside.difference(&wanted) {
        // A folder that went away took its watch with it.
        let _ = watcher.unwatch(gone);
    }
    // One that cannot be watched is tried again at the next change.
    *beside = wanted
        .into_iter()
        .filter(|dir| {
            beside.contains(dir) || watcher.watch(dir, RecursiveMode::NonRecursive).is_ok()
        })
        .collect();
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn heard(rx: &mut broadcast::Receiver<()>) {
        tokio::time::timeout(Duration::from_secs(20), rx.recv())
            .await
            .expect("the change is heard")
            .unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_file_written_outside_is_heard_and_a_linked_one_too() {
        let root = ahjo_testkit::fresh_dir("relays-outside");
        let store = Store::new(&root);
        let (tx, mut rx) = broadcast::channel(32);
        let watch = watch(&store, tx).unwrap();
        let relay = "schema = 9\nid = \"msn_a\"\nslug = \"a\"\ntitle = \"A\"\nrev = 1\n";
        std::fs::write(root.join("relays/a.relay.toml"), relay).unwrap();
        heard(&mut rx).await;
        assert_eq!(store.list_relays().unwrap()[0].title, "A");

        // Listing reads every file; reading is no change.
        let quiet = SETTLE * 4;
        assert!(tokio::time::timeout(quiet, rx.recv()).await.is_err());

        // A layout is on the boards the lists draw.
        std::fs::write(root.join("layout/a.layout.toml"), "by_hand = true\n").unwrap();
        heard(&mut rx).await;

        let project = root.join("project");
        std::fs::create_dir_all(&project).unwrap();
        let target = project.join("b.relay.toml");
        let linked = relay.replace("msn_a", "msn_b").replace("\"a\"", "\"b\"");
        std::fs::write(&target, &linked).unwrap();
        std::os::unix::fs::symlink(&target, root.join("relays/b.relay.toml")).unwrap();
        heard(&mut rx).await;
        std::fs::write(&target, linked.replace("\"A\"", "\"Changed\"")).unwrap();
        heard(&mut rx).await;
        let listed = store.list_relays().unwrap();
        assert!(listed.iter().any(|l| l.title == "Changed"), "{listed:?}");

        // A link made before its file: the file's coming is heard.
        let late = project.join("c.relay.toml");
        std::os::unix::fs::symlink(&late, root.join("relays/c.relay.toml")).unwrap();
        heard(&mut rx).await;
        std::fs::write(
            &late,
            linked.replace("msn_b", "msn_c").replace("\"b\"", "\"c\""),
        )
        .unwrap();
        heard(&mut rx).await;

        // The linked file's folder goes and comes back, as a branch without
        // it and one with it are checked out.
        std::fs::remove_dir_all(&project).unwrap();
        heard(&mut rx).await;
        std::fs::create_dir(&project).unwrap();
        heard(&mut rx).await;
        std::fs::write(&target, &linked).unwrap();
        heard(&mut rx).await;

        // The folder put there anew is watched as the first was.
        std::fs::rename(root.join("relays"), root.join("before")).unwrap();
        heard(&mut rx).await;
        std::fs::create_dir(root.join("relays")).unwrap();
        heard(&mut rx).await;
        std::fs::write(root.join("relays/a.relay.toml"), relay).unwrap();
        heard(&mut rx).await;
        drop(watch);
        std::fs::remove_dir_all(root).unwrap();
    }
}
