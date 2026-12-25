#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(any(windows, test))]
mod monitor;
#[cfg(windows)]
mod win;

#[cfg(windows)]
fn main() {
    win::run()
}

#[cfg(not(windows))]
fn main() {
    eprintln!("Neko Status 需要 Windows x64。可用 cargo test --locked 运行采样检查。");
    std::process::exit(1);
}
