// Pas de console noire derrière la fenêtre sous Windows
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    notes_fpa_lib::run()
}
