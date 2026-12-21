//! Icône des raccourcis Notes FPA (bureau, menu Démarrer, épinglé à la barre des tâches) dans la couleur choisie.
//! La barre des tâches affiche l'icône du raccourci de l'app, pas celle de la fenêtre : il faut modifier les .lnk.
//! Seuls les raccourcis qui pointent vers cet exécutable sont touchés ; `None` = icône d'origine (celle de l'exe).

use std::path::{Path, PathBuf};

#[cfg(windows)]
pub fn set_icons(links: &[PathBuf], exe: &Path, icon: Option<&Path>) -> Result<usize, String> {
    use windows::core::{Interface, HSTRING, PCWSTR};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, IPersistFile, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READWRITE,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, SHChangeNotify, ShellLink, SHCNE_ASSOCCHANGED, SHCNF_IDLIST};

    fn text(buf: &[u16]) -> String {
        String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())])
    }
    let exe = exe.to_string_lossy().to_lowercase();
    let wanted = icon.map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let mut changed = 0;
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        for path in links.iter().filter(|p| p.exists()) {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).map_err(|e| e.to_string())?;
            let file: IPersistFile = link.cast().map_err(|e| e.to_string())?;
            if file.Load(&HSTRING::from(path.as_os_str()), STGM_READWRITE).is_err() {
                continue;
            }
            let mut target = [0u16; 1024];
            if link.GetPath(&mut target, std::ptr::null_mut(), 0).is_err() || text(&target).to_lowercase() != exe {
                continue;
            }
            let mut current = [0u16; 1024];
            let mut index = 0i32;
            let _ = link.GetIconLocation(&mut current, &mut index);
            if text(&current).eq_ignore_ascii_case(&wanted) {
                continue;
            }
            link.SetIconLocation(&HSTRING::from(wanted.as_str()), 0).map_err(|e| e.to_string())?;
            file.Save(PCWSTR::null(), true).map_err(|e| e.to_string())?;
            changed += 1;
        }
        if changed > 0 {
            SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
        }
    }
    Ok(changed)
}

#[cfg(not(windows))]
pub fn set_icons(_links: &[PathBuf], _exe: &Path, _icon: Option<&Path>) -> Result<usize, String> {
    Ok(0)
}
