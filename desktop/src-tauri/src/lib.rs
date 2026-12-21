//! Notes FPA pour Windows et macOS : la même interface que notes.html, dans une fenêtre native.
//! Les données sont des fichiers JSON dans %APPDATA%\notes_fpa (Windows) ou
//! ~/Library/Application Support/notes_fpa (macOS), jamais dans le navigateur.

mod shortcuts;
mod storage;

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use storage::{conflict_copies, daily_backup, ico_bytes, key_path, list_backups, migrate_dir, read_backup, sync_write_file, write_atomic, SYNC_FILE};

use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;
use tauri_plugin_updater::UpdaterExt;

/// Nom du dossier des données dans %APPDATA% ou Application Support (indépendant de l'identifiant de l'app).
const DATA_DIR_NAME: &str = "notes_fpa";

fn data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app.path().data_dir().map_err(|e| e.to_string())?.join(DATA_DIR_NAME);
    // v1.0 rangeait les données dans %APPDATA%\ch.ryanrusc.notesfpa : on les déplace une fois
    if let Ok(old) = app.path().app_data_dir() {
        migrate_dir(&old, &dir).map_err(|e| format!("Déplacement des données de la v1.0 impossible : {e}"))?;
    }
    fs::create_dir_all(dir.join("backups")).map_err(|e| format!("Dossier de données inaccessible : {e}"))?;
    Ok(dir)
}

/// Tous les fichiers de données au démarrage (clé = nom sans « .json »).
#[tauri::command]
fn kv_load_all(app: AppHandle) -> Result<HashMap<String, String>, String> {
    let dir = data_dir(&app)?;
    let mut out = HashMap::new();
    for entry in fs::read_dir(&dir).map_err(|e| e.to_string())? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Some(key) = path.file_stem().and_then(|s| s.to_str()) {
            let text = fs::read_to_string(&path).map_err(|e| format!("Lecture de {key}.json impossible : {e}"))?;
            out.insert(key.to_string(), text);
        }
    }
    Ok(out)
}

#[tauri::command]
fn kv_set(app: AppHandle, key: String, value: String, today: String) -> Result<(), String> {
    let dir = data_dir(&app)?;
    let path = key_path(&dir, &key)?;
    if key == "notes" {
        // Une sauvegarde ratée ne doit pas empêcher d'enregistrer
        let _ = daily_backup(&dir, &today);
    }
    write_atomic(&path, &value).map_err(|e| format!("Enregistrement impossible : {e}"))
}

#[tauri::command]
fn kv_remove(app: AppHandle, key: String) -> Result<(), String> {
    let path = key_path(&data_dir(&app)?, &key)?;
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
        _ => Ok(()),
    }
}

/// Export : boîte « Enregistrer sous ». `false` si l'utilisateur annule.
#[tauri::command]
async fn export_file(app: AppHandle, content: String, file_name: String) -> Result<bool, String> {
    let ext = file_name.rsplit('.').next().unwrap_or("json").to_string();
    let chosen = app
        .dialog()
        .file()
        .set_title("Enregistrer")
        .set_file_name(&file_name)
        .add_filter("Notes FPA", &[ext.as_str()])
        .blocking_save_file();
    let Some(chosen) = chosen else { return Ok(false) };
    let path = chosen.into_path().map_err(|e| e.to_string())?;
    fs::write(&path, content).map_err(|e| format!("Export impossible : {e}"))?;
    Ok(true)
}

#[tauri::command]
fn data_dir_path(app: AppHandle) -> Result<String, String> {
    Ok(data_dir(&app)?.to_string_lossy().into_owned())
}

#[tauri::command]
fn open_data_dir(app: AppHandle) -> Result<(), String> {
    let dir = data_dir(&app)?;
    app.opener().open_path(dir.to_string_lossy(), None::<&str>).map_err(|e| e.to_string())
}

/// Seul lien externe de l'app : le site de l'auteur, ouvert dans le navigateur par défaut.
#[tauri::command]
fn open_site(app: AppHandle) -> Result<(), String> {
    app.opener().open_url("https://ryanrusc.ch", None::<&str>).map_err(|e| e.to_string())
}

// --- Sauvegardes quotidiennes (backups\notes-AAAA-MM-JJ.json) ---

#[derive(serde::Serialize)]
struct Backup {
    day: String,
    size: u64,
}

#[tauri::command]
fn backups_list(app: AppHandle) -> Result<Vec<Backup>, String> {
    let list = list_backups(&data_dir(&app)?).map_err(|e| e.to_string())?;
    Ok(list.into_iter().map(|(day, size)| Backup { day, size }).collect())
}

#[tauri::command]
fn backup_read(app: AppHandle, day: String) -> Result<String, String> {
    read_backup(&data_dir(&app)?, &day)
}

/// Icône dans la couleur choisie : fenêtre + raccourcis (bureau, menu Démarrer, barre des tâches).
/// `images` = PNG carrés rendus par la page (16, 32, 48, 256 px) ; « bleu » = icône d'origine.
/// Renvoie le nombre de raccourcis modifiés. macOS : icône fixe du paquet .app, rien à faire.
#[tauri::command]
fn set_app_icon(app: AppHandle, accent: String, images: Vec<(u32, Vec<u8>)>) -> Result<usize, String> {
    if accent.is_empty() || accent.len() > 20 || !accent.chars().all(|c| c.is_ascii_lowercase()) {
        return Err("couleur inconnue".into());
    }
    if images.iter().map(|(_, png)| png.len()).sum::<usize>() > 2_000_000 {
        return Err("icône trop grande".into());
    }
    if cfg!(target_os = "macos") {
        return Ok(0);
    }
    if let (Some(window), Some((_, png))) = (app.get_webview_window("main"), images.iter().max_by_key(|(size, _)| *size)) {
        let image = tauri::image::Image::from_bytes(png).map_err(|e| e.to_string())?;
        window.set_icon(image).map_err(|e| e.to_string())?;
    }
    let icon = if accent == "bleu" {
        None
    } else {
        let dir = data_dir(&app)?.join("icones");
        fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        // Un fichier par couleur : Windows garde les icônes en cache selon le chemin
        let path = dir.join(format!("notes-fpa-{accent}.ico"));
        if !path.exists() {
            fs::write(&path, ico_bytes(&images)?).map_err(|e| e.to_string())?;
        }
        Some(path)
    };
    let roaming = app.path().data_dir().map_err(|e| e.to_string())?;
    let mut links = vec![
        roaming.join(r"Microsoft\Windows\Start Menu\Programs\Notes FPA.lnk"),
        roaming.join(r"Microsoft\Internet Explorer\Quick Launch\User Pinned\TaskBar\Notes FPA.lnk"),
    ];
    if let Ok(desktop) = app.path().desktop_dir() {
        links.push(desktop.join("Notes FPA.lnk"));
    }
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    shortcuts::set_icons(&links, &exe, icon.as_deref())
}

/// Notification du système (rappel de test). Texte court uniquement.
#[tauri::command]
fn notify(app: AppHandle, title: String, body: String) -> Result<(), String> {
    if title.chars().count() > 120 || body.chars().count() > 300 {
        return Err("notification trop longue".into());
    }
    app.notification().builder().title(title).body(body).show().map_err(|e| e.to_string())
}

// --- Synchro OneDrive : un fichier dans un dossier synchronisé par le client OneDrive ---

/// Dossier proposé : « Notes FPA » dans le OneDrive scolaire/pro (eduvaud), sinon le OneDrive perso.
#[tauri::command]
fn sync_default_dir(app: AppHandle) -> Option<String> {
    onedrive_dir(&app).map(|p| p.join("Notes FPA").to_string_lossy().into_owned())
}

/// Windows : le client OneDrive publie ses dossiers dans des variables d'environnement.
#[cfg(not(target_os = "macos"))]
fn onedrive_dir(_app: &AppHandle) -> Option<PathBuf> {
    ["OneDriveCommercial", "OneDrive"]
        .iter()
        .filter_map(|v| std::env::var_os(v))
        .map(PathBuf::from)
        .find(|p| p.is_dir())
}

/// macOS : ~/Library/CloudStorage/OneDrive-<organisation>.
#[cfg(target_os = "macos")]
fn onedrive_dir(app: &AppHandle) -> Option<PathBuf> {
    storage::onedrive_mac(&app.path().home_dir().ok()?)
}

/// Choix manuel du dossier (boîte du système), en partant du dossier proposé.
#[tauri::command]
async fn sync_pick_dir(app: AppHandle) -> Option<String> {
    let mut dialog = app.dialog().file().set_title("Dossier OneDrive pour Notes FPA");
    if let Some(start) = onedrive_dir(&app) {
        dialog = dialog.set_directory(start);
    }
    let picked = dialog.blocking_pick_folder()?;
    picked.into_path().ok().map(|p| p.to_string_lossy().into_owned())
}

#[derive(serde::Serialize)]
struct SyncFile {
    content: Option<String>,
    conflicts: Vec<String>,
}

#[tauri::command]
fn sync_read(dir: String) -> Result<SyncFile, String> {
    let dir = PathBuf::from(dir);
    if !dir.parent().is_some_and(|p| p.exists()) {
        return Err("dossier OneDrive introuvable (OneDrive est-il installé et connecté ?)".into());
    }
    let content = match fs::read_to_string(dir.join(SYNC_FILE)) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("lecture impossible : {e}")),
    };
    Ok(SyncFile { content, conflicts: conflict_copies(&dir) })
}

/// `true` = écrit ; `false` = le fichier a été modifié par un autre ordinateur (conflit, rien n'est écrit).
#[tauri::command]
fn sync_write(dir: String, content: String, expected: Option<String>, force: bool) -> Result<bool, String> {
    sync_write_file(&PathBuf::from(dir), &content, expected.as_deref(), force).map_err(|e| format!("écriture impossible : {e}"))
}

#[tauri::command]
fn open_sync_dir(app: AppHandle, dir: String) -> Result<(), String> {
    app.opener().open_path(dir, None::<&str>).map_err(|e| e.to_string())
}

/// « Signaler un bug » : ouvre l'app de mail par défaut, toujours vers la même adresse.
/// `query` = « ?subject=…&body=… » déjà encodé (pas d'espace ni de retour à la ligne).
#[tauri::command]
fn report_bug(app: AppHandle, query: String) -> Result<(), String> {
    if !query.starts_with("?subject=") || query.chars().any(|c| c.is_whitespace() || c.is_control()) || query.len() > 6000 {
        return Err("message invalide".into());
    }
    app.opener()
        .open_url(format!("mailto:contact@ryanrusc.ch{query}"), None::<&str>)
        .map_err(|e| format!("aucune app de mail n'a pu s'ouvrir ({e})"))
}

/// Nom de l'ordinateur, affiché dans les conflits (« modifiées sur PC-MAISON »).
#[tauri::command]
fn device_name() -> String {
    computer_name().filter(|n| !n.is_empty()).unwrap_or_else(|| "un autre ordinateur".into())
}

#[cfg(not(target_os = "macos"))]
fn computer_name() -> Option<String> {
    std::env::var("COMPUTERNAME").ok()
}

/// Nom choisi dans Réglages Système → Général → Partage (« MacBook de Léa »).
#[cfg(target_os = "macos")]
fn computer_name() -> Option<String> {
    let out = std::process::Command::new("/usr/sbin/scutil").args(["--get", "ComputerName"]).output().ok()?;
    Some(String::from_utf8(out.stdout).ok()?.trim().to_string())
}

/// Version disponible sur GitHub, ou `None` (à jour, hors ligne…).
#[tauri::command]
async fn check_update(app: AppHandle) -> Result<Option<String>, String> {
    let updater = app.updater().map_err(|e| e.to_string())?;
    Ok(updater.check().await.map_err(|e| e.to_string())?.map(|u| u.version))
}

/// Télécharge, vérifie la signature, installe puis relance l'app.
#[tauri::command]
async fn install_update(app: AppHandle) -> Result<(), String> {
    let updater = app.updater().map_err(|e| e.to_string())?;
    let Some(update) = updater.check().await.map_err(|e| e.to_string())? else {
        return Ok(());
    };
    update
        .download_and_install(|_, _| {}, || {})
        .await
        .map_err(|e| format!("Mise à jour impossible : {e}"))?;
    app.restart();
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        // Une seule fenêtre à la fois : deux instances écraseraient mutuellement leurs données
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.unminimize();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .invoke_handler(tauri::generate_handler![
            kv_load_all,
            kv_set,
            kv_remove,
            export_file,
            data_dir_path,
            open_data_dir,
            open_site,
            check_update,
            install_update,
            sync_default_dir,
            sync_pick_dir,
            sync_read,
            sync_write,
            open_sync_dir,
            device_name,
            report_bug,
            backups_list,
            backup_read,
            notify,
            set_app_icon
        ])
        .run(tauri::generate_context!())
        .expect("Notes FPA n'a pas pu démarrer");
}
