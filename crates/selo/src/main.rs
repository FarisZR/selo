#[cfg(target_os = "linux")]
mod audio;
#[cfg(target_os = "linux")]
mod battery;
#[cfg(target_os = "linux")]
mod bus;
#[cfg(target_os = "linux")]
mod cli;
#[cfg(target_os = "linux")]
mod clipboard;
#[cfg(target_os = "linux")]
mod daemon;
#[cfg(target_os = "linux")]
mod desktop;
#[cfg(target_os = "linux")]
mod i18n;
#[cfg(target_os = "linux")]
mod media;
#[cfg(target_os = "linux")]
mod notify;
#[cfg(target_os = "linux")]
mod reports;
#[cfg(target_os = "linux")]
mod service;
#[cfg(target_os = "linux")]
mod system;

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    reports::install();
    cli::main()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("The Selo daemon only runs on Linux so far.");
    std::process::exit(1);
}
