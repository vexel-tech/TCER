// Prevents an additional console window on Windows in release builds (portable .exe).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    tcer_desktop_lib::run();
}
