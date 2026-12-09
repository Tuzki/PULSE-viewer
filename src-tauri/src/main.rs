#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod watcher;

use pulse_wave_core::{encode_window, Dataset, DatasetInfo, DatasetRegistry, Trace, Viewport};
use std::{path::PathBuf, sync::Mutex};
use tauri::{ipc::Response, AppHandle, Emitter, Manager, State};

#[derive(Default)]
struct Viewer {
    registry: Mutex<DatasetRegistry>,
    watch: Mutex<watcher::WatchState>,
    incoming: Mutex<Vec<PathBuf>>,
}

type CommandResult<T> = Result<T, String>;

async fn compute<T: Send + 'static>(
    f: impl FnOnce() -> anyhow::Result<T> + Send + 'static,
) -> CommandResult<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("{e:#}"))
}

#[tauri::command]
fn incoming(viewer: State<Viewer>) -> Vec<PathBuf> {
    std::mem::take(&mut *viewer.incoming.lock().unwrap())
}

#[tauri::command]
fn dataset_list(viewer: State<Viewer>) -> Vec<DatasetInfo> {
    viewer.registry.lock().unwrap().list()
}

#[tauri::command]
async fn import_files(
    app: AppHandle,
    paths: Vec<PathBuf>,
    append: bool,
) -> CommandResult<Vec<DatasetInfo>> {
    compute(move || {
        anyhow::ensure!(!paths.is_empty(), "请选择至少一个文件");
        let datasets = Dataset::open_plan(paths)?
            .into_iter()
            .map(Dataset::open)
            .collect::<anyhow::Result<Vec<_>>>()?;
        let viewer = app.state::<Viewer>();
        let mut registry = viewer.registry.lock().unwrap();
        if !append {
            viewer.watch.lock().unwrap().reset();
        }
        registry.import(datasets, append);
        Ok(registry.list())
    })
    .await
}

#[tauri::command]
fn remove_dataset(viewer: State<Viewer>, id: u64) -> Vec<DatasetInfo> {
    let mut registry = viewer.registry.lock().unwrap();
    viewer.watch.lock().unwrap().disable(id);
    registry.remove(id);
    registry.list()
}

#[tauri::command]
fn time_offset(viewer: State<Viewer>, id: u64, offset: f64) -> CommandResult<Vec<DatasetInfo>> {
    let mut registry = viewer.registry.lock().unwrap();
    registry
        .set_offset(id, offset)
        .map_err(|e| format!("{e:#}"))?;
    Ok(registry.list())
}

#[tauri::command]
fn auto_reload(viewer: State<Viewer>, id: u64, enabled: bool) -> CommandResult<()> {
    let registry = viewer.registry.lock().unwrap();
    let dataset = &registry.get(id).map_err(|e| e.to_string())?.dataset;
    let mut watcher = viewer.watch.lock().unwrap();
    if enabled {
        watcher.enable(id, dataset).map_err(|e| format!("{e:#}"))?;
    } else {
        watcher.disable(id);
    }
    Ok(())
}

#[tauri::command]
async fn window_query(
    app: AppHandle,
    traces: Vec<Trace>,
    view: Viewport,
) -> CommandResult<Response> {
    compute(move || {
        let plan = app
            .state::<Viewer>()
            .registry
            .lock()
            .unwrap()
            .plan(traces)?;
        Ok(Response::new(encode_window(plan.window(view)?)))
    })
    .await
}

#[tauri::command]
async fn cursor_query(
    app: AppHandle,
    traces: Vec<Trace>,
    times: [f64; 2],
) -> CommandResult<Response> {
    compute(move || {
        let plan = app
            .state::<Viewer>()
            .registry
            .lock()
            .unwrap()
            .plan(traces)?;
        let bytes: Vec<_> = plan
            .cursor(times)?
            .into_iter()
            .flatten()
            .flat_map(f64::to_le_bytes)
            .collect();
        Ok(Response::new(bytes))
    })
    .await
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .manage(Viewer::default())
        .setup(|app| {
            let viewer = app.state::<Viewer>();
            *viewer.incoming.lock().unwrap() = std::env::args_os()
                .skip(1)
                .filter(|arg| !arg.to_string_lossy().starts_with("-psn_"))
                .map(PathBuf::from)
                .collect();
            if let Err(error) = watcher::start(app.handle().clone()) {
                eprintln!("auto-reload: {error:#}");
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            incoming,
            dataset_list,
            import_files,
            remove_dataset,
            time_offset,
            auto_reload,
            window_query,
            cursor_query
        ])
        .build(tauri::generate_context!())
        .expect("could not build pulse-viewer")
        .run(|_app, _event| {
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Opened { urls } = _event {
                let viewer = _app.state::<Viewer>();
                viewer
                    .incoming
                    .lock()
                    .unwrap()
                    .extend(urls.into_iter().filter_map(|url| url.to_file_path().ok()));
                let _ = _app.emit("files-incoming", ());
            }
        });
}
