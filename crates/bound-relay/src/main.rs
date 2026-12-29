//! Starts a relay, or lets someone in.
use std::{
    net::{Ipv4Addr, Ipv6Addr, SocketAddr},
    path::Path, process::ExitCode, time::Duration};

use bound_relay::{
    config::{Config, data_dir, read_url},
    http::{App, internal, now, public},
    log,
    parts::DiskParts,
    store::SqliteStore,
};
use bound_relay_core::{INVITE_SECONDS, RelayStore as _, hash_invite};
use bound_wire::{Invite, write_relay_code};
use qrcode::{QrCode, render::unicode};
use serde_json::json;
use tokio::{net::TcpListener, signal::unix};

/// How long requests may take to finish once the relay has to stop.
const DRAIN_LIMIT: Duration = Duration::from_secs(10);
const USAGE: &str = "Usage: bound-relay [invite | healthcheck]\nWithout a command, it starts the relay.";

fn setting(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

#[tokio::main]
async fn main() -> ExitCode {
    let command: Vec<String> = std::env::args().skip(1).collect();
    let result = match command.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => serve().await.inspect_err(|reason| log::error("start_failed", json!({ "reason": reason }))),
        ["invite"] => invite().inspect_err(|reason| eprintln!("No invite was made: {reason}")),
        ["healthcheck"] => healthcheck().await.inspect_err(|reason| eprintln!("{reason}")),
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    if result.is_ok() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn open_store(folder: &Path) -> Result<SqliteStore, String> {
    std::fs::create_dir_all(folder).map_err(|error| format!("the data folder can't be used: {}", error.kind()))?;
    SqliteStore::open(&folder.join("relay.sqlite"))
}

async fn serve() -> Result<(), String> {
    let config = Config::load(setting)?;
    let store = open_store(&config.data_dir)?;
    let parts = DiskParts::open(&config.data_dir.join("transfers"));
    let parts = parts.map_err(|error| format!("the data folder can't be used: {}", error.kind()))?;
    let bind = async |address: SocketAddr| {
        let listener = TcpListener::bind(address).await;
        listener.map_err(|error| format!("can't listen on {address}: {}", error.kind()))
    };
    let (outside, inside) = (bind(config.listen).await?, bind(config.internal_listen).await?);
    let about = json!({"listen": config.listen.to_string(), "internal": config.internal_listen.to_string(), "version": env!("CARGO_PKG_VERSION")});
    let app = App::new(config, store, parts)?;
    let [mut term, mut int] = [unix::SignalKind::terminate(), unix::SignalKind::interrupt()].map(unix::signal);
    let (term, int) = (term.as_mut().map_err(|error| error.to_string())?, int.as_mut().map_err(|error| error.to_string())?);
    log::info("started", about);

    let cleaner = app.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(Duration::from_secs(60));
        loop {
            every.tick().await;
            cleaner.clean_up();
        }
    });
    // It stays up until the end, so that it can say that the relay is stopping.
    tokio::spawn(axum::serve(inside, internal(app.clone())).into_future());

    let stopped = app.clone();
    let service = public(app.clone()).into_make_service_with_connect_info::<SocketAddr>();
    let server = axum::serve(outside, service).with_graceful_shutdown(async move { stopped.stopped().await });
    let server = tokio::spawn(server.into_future());
    tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
    app.stop();
    let finished = tokio::time::timeout(DRAIN_LIMIT, server).await.is_ok();
    log::info("stopped", json!({ "finished_all_requests": finished }));
    Ok(())
}

/// Prints a code that lets one person in. The relay can be running or not.
fn invite() -> Result<(), String> {
    let relay = read_url(setting("BOUND_PUBLIC_URL"))?;
    let mut code = [0; 16];
    getrandom::fill(&mut code).map_err(|_| "there's no randomness")?;
    let mut store = open_store(&data_dir(setting))?;
    store.add_invite(hash_invite(&code), now() + INVITE_SECONDS).map_err(|_| "it can't be saved")?;
    let text = write_relay_code(&Invite { relay, code });
    let picture = QrCode::new(&text).map_err(|_| "it doesn't fit in a QR code")?;
    // Dark on light, as most terminals are dark and some scanners need it.
    let picture = picture.render::<unicode::Dense1x2>().dark_color(unicode::Dense1x2::Light).light_color(unicode::Dense1x2::Dark).build();
    println!("{picture}\n\nIn Bound, add a relay and scan this code, or paste this:\n\n{text}\n");
    println!("It works once, for 24 hours. Whoever has it can use this relay.");
    Ok(())
}

/// Lets a container check itself, as the image has no other programs.
async fn healthcheck() -> Result<(), String> {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let address = setting("BOUND_INTERNAL_LISTEN").and_then(|text| text.trim().parse::<SocketAddr>().ok());
    let mut address = address.unwrap_or(SocketAddr::from(([127, 0, 0, 1], 9090)));
    match address {
        SocketAddr::V4(v4) if v4.ip().is_unspecified() => address.set_ip(Ipv4Addr::LOCALHOST.into()),
        SocketAddr::V6(v6) if v6.ip().is_unspecified() => address.set_ip(Ipv6Addr::LOCALHOST.into()),
        _ => {}
    }
    let check = async {
        let mut stream = tokio::net::TcpStream::connect(address).await?;
        stream.write_all(b"GET /livez HTTP/1.0\r\n\r\n").await?;
        let mut start = [0; 12];
        stream.read_exact(&mut start).await?;
        std::io::Result::Ok(start.ends_with(b"200"))
    };
    match tokio::time::timeout(Duration::from_secs(3), check).await {
        Ok(Ok(true)) => Ok(()),
        _ => Err("The relay doesn't answer.".into()),
    }
}
