#[cfg(target_os = "linux")]
mod app;
#[cfg(target_os = "linux")]
mod protocol;
#[cfg(target_os = "linux")]
mod service;

fn main() {
    #[cfg(target_os = "linux")]
    {
        if let Err(error) = app::run() {
            eprintln!("cime-ibus: {error}");
            std::process::exit(1);
        }
    }

    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("cime-ibus needs Linux and IBus; this build is a stub.");
        std::process::exit(1);
    }
}
