#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod media;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    sync::{atomic::Ordering, Mutex},
};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;
type Result<T> = std::result::Result<T, String>;

#[derive(Clone, Serialize, Deserialize)]
struct Paths {
    folder: PathBuf,
    history: PathBuf,
}
struct State {
    paths: Mutex<Paths>,
    tmp: tempfile::TempDir,
}
fn settings(app: &AppHandle) -> PathBuf {
    app.path().app_config_dir().unwrap().join("paths.json")
}
fn records(path: &Path) -> Result<Vec<Value>> {
    match fs::read_to_string(path) {
        Ok(s) => s
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(|l| {
                serde_json::from_str::<Value>(l)
                    .ok()
                    .filter(|v| v["video_id"].is_string())
                    .ok_or("ไฟล์ประวัติไม่ถูกต้อง".into())
            })
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e.to_string()),
    }
}
fn save(path: &Path, data: &[u8]) -> Result<()> {
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir).map_err(|e| e.to_string())?;
    tmp.write_all(data).map_err(|e| e.to_string())?;
    tmp.persist(path).map_err(|e| e.to_string())?;
    Ok(())
}
#[tauri::command]
fn config(state: tauri::State<State>) -> Value {
    let p = state.paths.lock().unwrap();
    let history = records(&p.history);
    json!({"paths":*p,"error":history.as_ref().err(),"entries":history.unwrap_or_default()})
}
#[tauri::command]
async fn choose(app: AppHandle, history: bool) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let Some(dir) = app.dialog().file().blocking_pick_folder() else {
            return Ok(());
        };
        let dir = dir.into_path().map_err(|e| e.to_string())?;
        let state = app.state::<State>();
        let mut paths = state.paths.lock().unwrap();
        let mut next = paths.clone();
        if history {
            next.history = dir.join("download_history.jsonl");
            if next.history != paths.history {
                let mut entries = records(&next.history)?;
                if let Ok(old) = records(&paths.history) {
                    for row in old {
                        if !entries.contains(&row) {
                            entries.push(row)
                        }
                    }
                }
                let data = entries.iter().map(|r| format!("{r}\n")).collect::<String>();
                save(&next.history, data.as_bytes())?;
            }
        } else {
            next.folder = dir
        }
        save(&settings(&app), &serde_json::to_vec(&next).unwrap())?;
        *paths = next;
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
fn clear_history(state: tauri::State<State>) -> Result<()> {
    let paths = state.paths.lock().unwrap();
    records(&paths.history)?;
    save(&paths.history, b"")
}
#[tauri::command]
fn open_location(state: tauri::State<State>, id: Option<String>) -> Result<()> {
    let path = if let Some(id) = id {
        PathBuf::from(media::url(&id)?)
    } else {
        let folder = state.paths.lock().unwrap().folder.clone();
        fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        folder
    };
    Command::new("explorer.exe")
        .arg(path)
        .spawn()
        .map_err(|e| e.to_string())?;
    Ok(())
}
#[tauri::command]
fn stop(cancel: bool) {
    media::STOP.store(cancel, Ordering::SeqCst)
}
#[tauri::command]
async fn process(
    app: AppHandle,
    id: String,
    action: String,
    options: Option<media::Options>,
) -> Result<Value> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<State>();
        media::url(&id)?;
        match action.as_str() {
            "info" => media::info(&id),
            "preview" => {
                let tmp = tempfile::Builder::new()
                    .suffix(".wav")
                    .tempfile_in(state.tmp.path())
                    .map_err(|e| e.to_string())?
                    .into_temp_path();
                let mut sample = media::preview(&id, &tmp)?;
                let file = state.tmp.path().join(format!("{id}.wav"));
                tmp.persist(&file).map_err(|e| e.to_string())?;
                app.asset_protocol_scope()
                    .allow_file(&file)
                    .map_err(|e| e.to_string())?;
                sample["path"] = json!(file);
                Ok(sample)
            }
            "download" => {
                let paths = state.paths.lock().unwrap().clone();
                let mut row =
                    media::download(&app, &paths.folder, &id, &options.ok_or("ไม่มีตัวเลือก")?)?;
                let file = row["path"].as_str().unwrap();
                let _ = app.asset_protocol_scope().allow_file(file);
                if let Err(e) = fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(paths.history)
                    .and_then(|mut f| writeln!(f, "{row}"))
                {
                    row["warning"] = json!(format!("บันทึกประวัติไม่ได้ {e}"))
                }
                Ok(row)
            }
            _ => Err("คำสั่งไม่ถูกต้อง".into()),
        }
    })
    .await
    .map_err(|e| e.to_string())?
}
fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let paths = fs::read(settings(app.handle()))
                .ok()
                .and_then(|s| serde_json::from_slice(&s).ok())
                .unwrap_or(Paths {
                    folder: app.path().download_dir()?.join("StreamVault"),
                    history: std::env::current_exe()?
                        .parent()
                        .unwrap()
                        .join("download_history.jsonl"),
                });
            app.manage(State {
                paths: Mutex::new(paths),
                tmp: tempfile::tempdir()?,
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            config,
            choose,
            clear_history,
            open_location,
            stop,
            process
        ])
        .run(tauri::generate_context!())
        .expect("StreamVault");
}
