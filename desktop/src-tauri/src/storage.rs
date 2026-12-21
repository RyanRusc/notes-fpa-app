//! Fichiers de données, sans dépendance à Tauri (testable seul : `rustc --test src/storage.rs`).

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Nombre de sauvegardes quotidiennes gardées.
const BACKUPS_KEPT: usize = 14;

/// Clés autorisées : lettres minuscules, chiffres et tirets (elles deviennent des noms de fichiers).
pub fn key_path(dir: &Path, key: &str) -> Result<PathBuf, String> {
    let valid = !key.is_empty()
        && key.len() <= 64
        && key.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
    if !valid {
        return Err(format!("Clé invalide : {key}"));
    }
    Ok(dir.join(format!("{key}.json")))
}

/// Écrit d'abord un fichier temporaire puis le renomme : jamais de fichier à moitié écrit.
pub fn write_atomic(path: &Path, data: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("json.tmp");
    {
        let mut f = File::create(&tmp)?;
        f.write_all(data.as_bytes())?;
        f.sync_all()?;
    }
    fs::rename(&tmp, path)
}

/// Une copie par jour de notes.json (état de la veille), les 14 plus récentes gardées.
pub fn daily_backup(dir: &Path, today: &str) -> std::io::Result<()> {
    let current = dir.join("notes.json");
    let valid_day = today.len() == 10 && today.chars().all(|c| c.is_ascii_digit() || c == '-');
    if !current.exists() || !valid_day {
        return Ok(());
    }
    let backups = dir.join("backups");
    let target = backups.join(format!("notes-{today}.json"));
    if !target.exists() {
        fs::copy(&current, &target)?;
    }
    let mut files: Vec<PathBuf> = fs::read_dir(&backups)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("notes-") && n.ends_with(".json"))
        })
        .collect();
    files.sort();
    let excess = files.len().saturating_sub(BACKUPS_KEPT);
    for old in &files[..excess] {
        let _ = fs::remove_file(old);
    }
    Ok(())
}

/// Déplace les données d'un ancien dossier vers le nouveau, si l'ancien a des notes et pas le nouveau.
/// `true` si quelque chose a été déplacé.
pub fn migrate_dir(old: &Path, new: &Path) -> std::io::Result<bool> {
    if old == new || !old.join("notes.json").exists() || new.join("notes.json").exists() {
        return Ok(false);
    }
    if !new.exists() && fs::rename(old, new).is_ok() {
        return Ok(true);
    }
    // Dossier déjà créé (vide) ou autre volume : copie complète, puis suppression de l'ancien
    copy_dir(old, new)?;
    fs::remove_dir_all(old)?;
    Ok(true)
}

fn copy_dir(from: &Path, to: &Path) -> std::io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}

/// Fichier écrit dans le dossier OneDrive (même format qu'un export, + savedAt et device).
fn is_day(day: &str) -> bool {
    day.len() == 10
        && day.char_indices().all(|(i, c)| if i == 4 || i == 7 { c == '-' } else { c.is_ascii_digit() })
}

/// Sauvegardes quotidiennes : (jour AAAA-MM-JJ, taille en octets), la plus récente d'abord.
pub fn list_backups(dir: &Path) -> std::io::Result<Vec<(String, u64)>> {
    let mut out: Vec<(String, u64)> = fs::read_dir(dir.join("backups"))?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let day = name.strip_prefix("notes-")?.strip_suffix(".json")?.to_string();
            is_day(&day).then(|| (day, e.metadata().map(|m| m.len()).unwrap_or(0)))
        })
        .collect();
    out.sort_by(|a, b| b.0.cmp(&a.0));
    Ok(out)
}

/// Contenu d'une sauvegarde ; seul un jour AAAA-MM-JJ est accepté (pas de chemin).
pub fn read_backup(dir: &Path, day: &str) -> Result<String, String> {
    if !is_day(day) {
        return Err("sauvegarde inconnue".into());
    }
    fs::read_to_string(dir.join("backups").join(format!("notes-{day}.json"))).map_err(|e| format!("lecture impossible : {e}"))
}

/// Fichier .ico à partir d'images PNG carrées (format accepté par Windows depuis Vista).
pub fn ico_bytes(images: &[(u32, Vec<u8>)]) -> Result<Vec<u8>, String> {
    if images.is_empty() || images.len() > 8 {
        return Err("nombre d'images invalide".into());
    }
    let mut out = vec![0, 0, 1, 0, images.len() as u8, 0];
    let mut offset = 6 + 16 * images.len() as u32;
    for (size, png) in images {
        if !(1..=256).contains(size) || !png.starts_with(b"\x89PNG") {
            return Err("image PNG invalide".into());
        }
        let side = if *size == 256 { 0 } else { *size as u8 };
        out.extend_from_slice(&[side, side, 0, 0, 1, 0, 32, 0]);
        out.extend_from_slice(&(png.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += png.len() as u32;
    }
    for (_, png) in images {
        out.extend_from_slice(png);
    }
    Ok(out)
}

/// Dossier OneDrive sur macOS : ~/Library/CloudStorage/OneDrive-<organisation>. Le compte scolaire passe avant
/// le compte perso ; les bibliothèques partagées (SharePoint) ne sont jamais proposées.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn onedrive_mac(home: &Path) -> Option<PathBuf> {
    let mut dirs: Vec<(bool, String, PathBuf)> = fs::read_dir(home.join("Library/CloudStorage"))
        .ok()?
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let account = name.strip_prefix("OneDrive")?.trim_start_matches('-').to_string();
            let shared = account.starts_with("SharedLibraries") || account.starts_with("Shared Libraries");
            let perso = account.is_empty() || account.starts_with("Person");
            (!shared && e.path().is_dir()).then(|| (perso, name, e.path()))
        })
        .collect();
    dirs.sort();
    dirs.into_iter().next().map(|(_, _, path)| path)
}

pub const SYNC_FILE: &str = "notes-fpa.json";

/// Valeur de `"savedAt"` dans un fichier de synchro (écrit par l'app, champ en tête).
pub fn saved_at(text: &str) -> Option<String> {
    let i = text.find("\"savedAt\"")?;
    let rest = text[i + 9..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    Some(rest[..rest.find('"')?].to_string())
}

/// Écrit le fichier de synchro, sauf s'il a été modifié ailleurs depuis notre dernière lecture/écriture
/// (`expected` = son `savedAt` d'alors). `Ok(false)` = conflit, rien n'est écrit.
pub fn sync_write_file(dir: &Path, content: &str, expected: Option<&str>, force: bool) -> std::io::Result<bool> {
    let parent_ok = dir.parent().is_some_and(|p| p.exists());
    if !parent_ok {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "dossier OneDrive introuvable"));
    }
    fs::create_dir_all(dir)?;
    let path = dir.join(SYNC_FILE);
    if !force {
        if let Ok(current) = fs::read_to_string(&path) {
            if saved_at(&current).as_deref() != expected {
                return Ok(false);
            }
        }
    }
    write_atomic(&path, content)?;
    Ok(true)
}

/// Copies créées par OneDrive quand deux ordinateurs ont modifié le fichier en même temps
/// (ex. « notes-fpa-PC-MAISON.json »).
pub fn conflict_copies(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|n| n.starts_with("notes-fpa") && n.ends_with(".json") && n != SYNC_FILE)
        .collect();
    out.sort();
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("notes-fpa-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("backups")).unwrap();
        dir
    }

    #[test]
    fn sauvegardes_listees_et_lues() {
        let dir = temp_dir("backups-list");
        fs::write(dir.join("backups/notes-2026-12-01.json"), "{\"a\":1}").unwrap();
        fs::write(dir.join("backups/notes-2026-12-02.json"), "{}").unwrap();
        fs::write(dir.join("backups/autre.json"), "x").unwrap();
        fs::write(dir.join("backups/notes-pas-un-jour.json"), "x").unwrap();
        let list = list_backups(&dir).unwrap();
        assert_eq!(list, vec![("2026-12-02".to_string(), 2), ("2026-12-01".to_string(), 7)]);
        assert_eq!(read_backup(&dir, "2026-12-01").unwrap(), "{\"a\":1}");
        assert!(read_backup(&dir, "../../x").is_err());
        assert!(read_backup(&dir, "2026-12-0/").is_err());
        assert!(read_backup(&dir, "2026-11-30").is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn ico_construit() {
        let png = b"\x89PNGxx".to_vec();
        let ico = ico_bytes(&[(16, png.clone()), (256, png.clone())]).unwrap();
        assert_eq!(&ico[..6], &[0, 0, 1, 0, 2, 0]);
        assert_eq!(ico[6], 16);
        assert_eq!(ico[22], 0); // 256 → 0
        assert_eq!(u32::from_le_bytes(ico[18..22].try_into().unwrap()), 38);
        assert_eq!(ico.len(), 38 + 2 * png.len());
        assert!(ico_bytes(&[(16, b"pas png".to_vec())]).is_err());
        assert!(ico_bytes(&[]).is_err());
    }

    #[test]
    fn cles_refusees() {
        let dir = temp_dir("cles");
        assert!(key_path(&dir, "notes").is_ok());
        assert!(key_path(&dir, "avant-import").is_ok());
        for bad in ["", "../x", "a/b", "Notes", "x.json", "c:\\x"] {
            assert!(key_path(&dir, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn ecriture_atomique_remplace() {
        let dir = temp_dir("atomique");
        let p = dir.join("notes.json");
        write_atomic(&p, "un").unwrap();
        write_atomic(&p, "deux").unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "deux");
        assert!(!dir.join("notes.json.tmp").exists());
    }

    #[test]
    fn sauvegardes_quotidiennes_14_max() {
        let dir = temp_dir("sauvegardes");
        fs::write(dir.join("notes.json"), "etat").unwrap();
        for d in 1..=20 {
            daily_backup(&dir, &format!("2027-01-{d:02}")).unwrap();
        }
        // Deuxième écriture le même jour : la copie du matin n'est pas remplacée
        fs::write(dir.join("notes.json"), "etat2").unwrap();
        daily_backup(&dir, "2027-01-20").unwrap();
        let mut names: Vec<String> = fs::read_dir(dir.join("backups"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names.len(), 14);
        assert_eq!(names[0], "notes-2027-01-07.json");
        assert_eq!(fs::read_to_string(dir.join("backups/notes-2027-01-20.json")).unwrap(), "etat");
        // Date invalide : rien
        daily_backup(&dir, "../../x").unwrap();
    }

    #[test]
    fn migration_depuis_la_v1_0() {
        let base = temp_dir("migration");
        let old = base.join("ch.ryanrusc.notesfpa");
        let new = base.join("notes_fpa");
        // Rien à déplacer
        assert!(!migrate_dir(&old, &new).unwrap());
        fs::create_dir_all(old.join("backups")).unwrap();
        fs::write(old.join("notes.json"), "v1").unwrap();
        fs::write(old.join("backups/notes-2026-12-01.json"), "veille").unwrap();
        // Nouveau dossier déjà créé mais vide → copie
        fs::create_dir_all(new.join("backups")).unwrap();
        assert!(migrate_dir(&old, &new).unwrap());
        assert_eq!(fs::read_to_string(new.join("notes.json")).unwrap(), "v1");
        assert_eq!(fs::read_to_string(new.join("backups/notes-2026-12-01.json")).unwrap(), "veille");
        assert!(!old.exists());
        // Ancien dossier réapparu (ex. v1.0 relancée) : le nouveau n'est jamais écrasé
        fs::create_dir_all(&old).unwrap();
        fs::write(old.join("notes.json"), "ancien").unwrap();
        assert!(!migrate_dir(&old, &new).unwrap());
        assert_eq!(fs::read_to_string(new.join("notes.json")).unwrap(), "v1");
        // Cas simple : renommage
        let new2 = base.join("autre");
        assert!(migrate_dir(&old, &new2).unwrap());
        assert_eq!(fs::read_to_string(new2.join("notes.json")).unwrap(), "ancien");
    }

    #[test]
    fn onedrive_scolaire_prefere_sur_mac() {
        let home = temp_dir("cloudstorage");
        assert_eq!(onedrive_mac(&home), None);
        let cloud = home.join("Library/CloudStorage");
        for d in ["GoogleDrive-x", "OneDrive-SharedLibraries-eduvaud"] {
            fs::create_dir_all(cloud.join(d)).unwrap();
        }
        assert_eq!(onedrive_mac(&home), None);
        fs::create_dir_all(cloud.join("OneDrive-Personnel")).unwrap();
        assert_eq!(onedrive_mac(&home), Some(cloud.join("OneDrive-Personnel")));
        fs::create_dir_all(cloud.join("OneDrive-eduvaud")).unwrap();
        assert_eq!(onedrive_mac(&home), Some(cloud.join("OneDrive-eduvaud")));
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn synchro_sans_ecraser_une_autre_version() {
        let base = temp_dir("synchro");
        let dir = base.join("Notes FPA");
        let v1 = "{\n\t\"savedAt\": \"2026-12-02T10:00:00.000Z\",\n\t\"modules\": []\n}";
        let v2 = "{\n\t\"savedAt\": \"2026-12-02T18:00:00.000Z\",\n\t\"modules\": []\n}";
        assert_eq!(saved_at(v1).as_deref(), Some("2026-12-02T10:00:00.000Z"));
        assert_eq!(saved_at("{}"), None);
        // Premier envoi : le dossier « Notes FPA » est créé
        assert!(sync_write_file(&dir, v1, None, false).unwrap());
        // Ce PC repart de v1 : écriture acceptée
        assert!(sync_write_file(&dir, v2, Some("2026-12-02T10:00:00.000Z"), false).unwrap());
        // Un autre PC repart encore de v1 : conflit, v2 intact
        assert!(!sync_write_file(&dir, v1, Some("2026-12-02T10:00:00.000Z"), false).unwrap());
        assert!(!sync_write_file(&dir, v1, None, false).unwrap());
        assert_eq!(fs::read_to_string(dir.join(SYNC_FILE)).unwrap(), v2);
        // Choix explicite de l'utilisateur
        assert!(sync_write_file(&dir, v1, None, true).unwrap());
        assert_eq!(fs::read_to_string(dir.join(SYNC_FILE)).unwrap(), v1);
        // Dossier OneDrive absent : erreur, rien n'est créé
        assert!(sync_write_file(&base.join("absent/Notes FPA"), v1, None, false).is_err());
        assert!(!base.join("absent").exists());
        // Copies de conflit OneDrive
        fs::write(dir.join("notes-fpa-PC-MAISON.json"), v2).unwrap();
        fs::write(dir.join("autre.json"), v2).unwrap();
        assert_eq!(conflict_copies(&dir), vec!["notes-fpa-PC-MAISON.json".to_string()]);
    }
}
