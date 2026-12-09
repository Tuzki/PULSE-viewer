use crate::Viewer;
use anyhow::{Context, Result};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use pulse_wave_core::Dataset;
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    sync::{mpsc, Arc},
    thread,
    time::Duration,
};
use tauri::{AppHandle, Emitter, Manager};

#[derive(Default)]
pub struct WatchState {
    watcher: Option<RecommendedWatcher>,
    dirs: BTreeMap<u64, BTreeSet<PathBuf>>,
}

impl WatchState {
    pub fn enable(&mut self, id: u64, dataset: &Dataset) -> Result<()> {
        let watcher = self.watcher.as_mut().context("文件监听器不可用")?;
        let mut dirs: BTreeSet<_> = dataset
            .watch_paths()
            .iter()
            .filter_map(|p| p.parent().map(Path::to_path_buf))
            .collect();
        for path in dataset.paths() {
            if let Some(plecs) = path.parent().filter(|p| p.ends_with("plecs")) {
                dirs.extend(plecs.parent().map(Path::to_path_buf));
            }
        }
        let mut added = Vec::new();
        for dir in &dirs {
            if self.dirs.values().all(|existing| !existing.contains(dir)) {
                if let Err(error) = watcher.watch(dir, RecursiveMode::NonRecursive) {
                    for path in added {
                        let _ = watcher.unwatch(path);
                    }
                    return Err(error).with_context(|| dir.display().to_string());
                }
                added.push(dir.as_path());
            }
        }
        self.dirs.insert(id, dirs);
        Ok(())
    }

    pub fn disable(&mut self, id: u64) {
        if let (Some(watcher), Some(dirs)) = (self.watcher.as_mut(), self.dirs.remove(&id)) {
            for dir in dirs {
                if self.dirs.values().all(|existing| !existing.contains(&dir)) {
                    let _ = watcher.unwatch(&dir);
                }
            }
        }
    }

    pub fn reset(&mut self) {
        for id in self.dirs.keys().copied().collect::<Vec<_>>() {
            self.disable(id);
        }
    }
}

pub fn start(app: AppHandle) -> Result<()> {
    let (tx, rx) = mpsc::channel::<notify::Result<Event>>();
    let watcher = notify::recommended_watcher(tx)?;
    app.state::<Viewer>().watch.lock().unwrap().watcher = Some(watcher);
    thread::Builder::new()
        .name("pulse-file-watch".into())
        .spawn(move || {
            while let Ok(first) = rx.recv() {
                let mut changed = BTreeSet::new();
                collect(&app, first, &mut changed);
                if changed.is_empty() {
                    continue;
                }
                // Event-driven debounce. Only wait after changes arrive, cap the
                // burst so continuous writes cannot starve all datasets.
                let deadline = std::time::Instant::now() + Duration::from_secs(2);
                while std::time::Instant::now() < deadline {
                    let Ok(event) = rx.recv_timeout(Duration::from_millis(300)) else {
                        break;
                    };
                    collect(&app, event, &mut changed);
                }
                reload(&app, &changed);
            }
        })?;
    Ok(())
}

fn collect(app: &AppHandle, result: notify::Result<Event>, paths: &mut BTreeSet<PathBuf>) {
    match result {
        Ok(event) if !matches!(event.kind, EventKind::Access(_)) => {
            paths.extend(event.paths);
        }
        Err(error) => {
            let _ = app.emit("reload-error", format!("文件监听：{error}"));
        }
        _ => {}
    }
}

#[derive(Serialize, Clone)]
struct Reloaded {
    id: u64,
    revision: u64,
}

fn reload(app: &AppHandle, changed: &BTreeSet<PathBuf>) {
    let viewer = app.state::<Viewer>();
    let targets = {
        let registry = viewer.registry.lock().unwrap();
        let watch = viewer.watch.lock().unwrap();
        registry
            .entries()
            .filter(|entry| {
                watch.dirs.contains_key(&entry.id)
                    && changed
                        .iter()
                        .any(|path| entry.dataset.matches_change(path))
            })
            .map(|entry| (entry.id, entry.dataset.clone()))
            .collect::<Vec<_>>()
    };
    for (id, previous) in targets {
        let mut result = Dataset::open(previous.input_paths().to_vec());
        for delay in [150, 450, 900] {
            if result.is_ok() {
                break;
            }
            thread::sleep(Duration::from_millis(delay));
            result = Dataset::open(previous.input_paths().to_vec());
        }
        let mut registry = viewer.registry.lock().unwrap();
        let watch = viewer.watch.lock().unwrap();
        if !watch.dirs.contains_key(&id)
            || registry.get(id).is_err()
            || !Arc::ptr_eq(&registry.get(id).unwrap().dataset, &previous)
        {
            continue;
        }
        match result {
            Ok(dataset) => {
                if !registry.replace(id, &previous, dataset) {
                    continue;
                }
                let revision = registry.get(id).unwrap().revision;
                let _ = app.emit("dataset-reloaded", Reloaded { id, revision });
            }
            Err(error) => {
                let _ = app.emit("reload-error", format!("[DS-{id}] {error:#}"));
            }
        }
    }
}
