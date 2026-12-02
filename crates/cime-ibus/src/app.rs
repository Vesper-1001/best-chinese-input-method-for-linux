//! Process startup: find the dictionary, connect to the IBus daemon, register
//! the factory and keep the process alive.

use std::env;
use std::error::Error;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::AtomicU32;
use std::sync::{Arc, Mutex};

use cime_core::{Dictionary, UserModel, default_dict_candidates, default_user_path};
use log::info;
use zbus::connection::Builder;
use zbus::names::WellKnownName;

use crate::protocol::{BUS_NAME, component_xml};
use crate::service::{Factory, Shared};

#[tokio::main]
pub async fn run() -> Result<(), Box<dyn Error>> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    if env::args().any(|arg| arg == "--version") {
        println!("cime-ibus {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    if let Some(flag) = env::args().position(|arg| arg == "--build-index") {
        let args: Vec<String> = env::args().collect();
        let input = args
            .get(flag + 1)
            .ok_or("--build-index requires INPUT and OUTPUT")?;
        let output = args
            .get(flag + 2)
            .ok_or("--build-index requires INPUT and OUTPUT")?;
        let dict = Dictionary::load(input)?;
        dict.write_index(output)?;
        println!("wrote {} entries to {}", dict.len(), output);
        return Ok(());
    }

    if env::args().any(|arg| arg == "--print-component-xml") {
        let executable = env::current_exe().unwrap_or_else(|_| PathBuf::from("cime-ibus"));
        print!("{}", component_xml(&executable.display().to_string()));
        return Ok(());
    }

    let dict_path = default_dict_candidates()
        .into_iter()
        .find(|path| path.exists())
        .ok_or("dictionary not found; install data/dict.tsv or set CIME_DICT")?;
    let dict = Arc::new(Dictionary::load(&dict_path)?);
    info!("loaded {} entries from {}", dict.len(), dict_path.display());

    let user_path = default_user_path().ok_or("cannot determine user data directory")?;
    let user = Arc::new(Mutex::new(UserModel::load(user_path)));
    info!("user model: {:?}", user.lock().unwrap().path());

    let address = get_ibus_addr()?;
    info!("connecting to IBus at {address}");
    let connection = Builder::address(address.as_str())?.build().await?;

    let shared = Arc::new(Shared {
        dict,
        user,
        next_engine_id: AtomicU32::new(1),
    });

    connection
        .object_server()
        .at("/org/freedesktop/IBus/Factory", Factory::new(shared))
        .await?;

    connection
        .request_name(WellKnownName::try_from(BUS_NAME)?)
        .await?;

    // If ibus-daemon exits or the private bus goes away, do not linger as an
    // orphaned engine process. `closed()` resolves when the socket closes.
    let watch = connection.clone();
    tokio::spawn(async move {
        watch.closed().await;
        info!("IBus connection closed; exiting");
        std::process::exit(0);
    });

    info!("CIME is ready");
    std::future::pending::<()>().await;
    Ok(())
}

/// Find the address of the IBus daemon's private D-Bus bus.
///
/// Mirrors `ibus_get_address()` / `ibus_get_socket_path()`: the environment
/// wins, then the per-display address file.
fn get_ibus_addr() -> Result<String, Box<dyn Error>> {
    if let Ok(address) = env::var("IBUS_ADDRESS")
        && !address.is_empty()
    {
        return Ok(address);
    }

    let file = if let Ok(path) = env::var("IBUS_ADDRESS_FILE") {
        PathBuf::from(path)
    } else {
        let config_home = env::var_os("XDG_CONFIG_HOME")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                env::var_os("HOME")
                    .filter(|value| !value.is_empty())
                    .map(|home| PathBuf::from(home).join(".config"))
            })
            .ok_or("neither XDG_CONFIG_HOME nor HOME is set")?;

        let machine_id = fs::read_to_string("/var/lib/dbus/machine-id")
            .or_else(|_| fs::read_to_string("/etc/machine-id"))
            .map(|value| value.trim().to_owned())
            .unwrap_or_else(|_| "machine-id".to_owned());

        let (host, display) = if let Ok(wayland) = env::var("WAYLAND_DISPLAY") {
            ("unix".to_owned(), wayland)
        } else {
            let x11 = env::var("DISPLAY")?;
            let (host, rest) = x11.split_once(':').unwrap_or(("", x11.as_str()));
            let display = rest.split('.').next().unwrap_or(rest);
            (
                if host.is_empty() {
                    "unix".to_owned()
                } else {
                    host.to_owned()
                },
                display.to_owned(),
            )
        };

        config_home
            .join("ibus/bus")
            .join(format!("{machine_id}-{host}-{display}"))
    };

    let contents = fs::read_to_string(&file)?;
    let lines: Vec<&str> = contents
        .lines()
        .filter(|line| !line.starts_with('#'))
        .collect();

    if let Some(pid) = lines
        .iter()
        .find_map(|line| line.strip_prefix("IBUS_DAEMON_PID="))
        .and_then(|value| value.trim().parse::<u32>().ok())
        && !std::path::Path::new("/proc").join(pid.to_string()).exists()
    {
        return Err(format!("IBus daemon pid {pid} is not running").into());
    }

    lines
        .iter()
        .find_map(|line| line.strip_prefix("IBUS_ADDRESS="))
        .map(str::to_owned)
        .ok_or_else(|| format!("IBUS_ADDRESS not found in {}", file.display()).into())
}
