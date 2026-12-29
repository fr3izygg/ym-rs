#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod api;
mod audio;
mod config;
mod crypto;
mod discord_rpc;
mod external;
mod gfx;
mod http;
mod mem;
mod models;
mod smtc;
mod stats;
mod ui;
mod win_ffi;

fn main() {
    ui::run_window();
}
