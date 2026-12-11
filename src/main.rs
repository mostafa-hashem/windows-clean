#![cfg_attr(not(test), windows_subsystem = "windows")]

#[cfg(not(windows))]
compile_error!("Windows Clean requires Windows.");

mod app_icons;
mod cleanup;
mod inventory;
mod strings;
mod ui;
mod win;

fn main() {
    ui::run();
}
