use anyhow::{Result, bail};
use devcroft_next_client::{Paths, probe, restart, stop};
use devcroft_next_host::server;

fn main() {
    if let Err(error) = run() {
        eprintln!("devcroft-next-host: {error:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [command] if command == "mcp-stdio" => devcroft_next_host::mcp::run_stdio_bridge(),
        [command] if command == "serve" => server::serve(&Paths::from_environment()?),
        [command, flag] if command == "status" && flag == "--json" => {
            let resolved = Paths::resolve_from_environment()?;
            let info = probe(&resolved.paths)?;
            let mut status = serde_json::json!({
                "channel": devcroft_next_protocol::CHANNEL,
                "protocol_major": devcroft_next_protocol::PROTOCOL_MAJOR,
                "connected": info.is_some(),
                "host_id": null,
                "checkout_strategy": null,
                "data_dir": resolved.paths.root.to_string_lossy(),
                "data_dir_overridden_by_env": resolved.overridden_by_env,
            });
            if let Some(info) = info {
                status["host_id"] = info.host_id.into();
                status["checkout_strategy"] = info.checkout_strategy.into();
            }
            println!("{status}");
            Ok(())
        }
        [command] if command == "stop" => {
            if let Some(info) = stop(&Paths::from_environment()?)? {
                println!("Stopped preview host {}", info.host_id);
            }
            Ok(())
        }
        [command] if command == "restart" => {
            let info = restart(&Paths::from_environment()?)?;
            println!("Started preview host {}", info.host_id);
            Ok(())
        }
        _ => bail!("usage: devcroft-next-host serve | status --json | stop | restart"),
    }
}
