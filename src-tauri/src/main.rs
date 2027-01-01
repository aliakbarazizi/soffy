// A release build on Windows is a window, not a console program.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    soffy_lib::run()
}
