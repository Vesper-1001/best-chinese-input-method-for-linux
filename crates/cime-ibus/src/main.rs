#[cfg(unix)]
mod app;
#[cfg(unix)]
mod protocol;
#[cfg(unix)]
mod service;

fn main() {
    #[cfg(unix)]
    {
        if let Err(error) = app::run() {
            eprintln!("cime-ibus: {error}");
            std::process::exit(1);
        }
    }

    #[cfg(not(unix))]
    {
        eprintln!("cime-ibus needs Linux and IBus; this build is a stub.");
        std::process::exit(1);
    }
}
