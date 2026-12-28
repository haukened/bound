use bound_upload_test::{
    config::Config,
    http::{self, App},
    log,
    store::{Limits, Store},
};
use serde_json::json;
use std::{net::SocketAddr, process::ExitCode, time::Duration};
use tokio::{net::TcpListener, signal::unix, sync::watch};

const DRAIN_LIMIT: Duration = Duration::from_secs(10);

#[tokio::main]
async fn main() -> ExitCode {
    // Lets a container check itself without a shell or curl in the image.
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        return healthcheck().await;
    }
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(reason) => {
            log::error("start_failed", json!({"reason": reason}));
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), String> {
    let config = Config::load(|k| std::env::var(k).ok())?;
    let limits = Limits {
        part: config.max_part_size,
        file: config.max_file_size,
        storage: config.max_storage,
        min_free: config.min_free_disk,
        unfinished: config.max_unfinished,
        lifetime_ms: config.lifetime_secs * 1000,
    };
    let store = Store::open(&config.data_dir, limits)
        .map_err(|e| format!("data directory can't be used: {}", e.kind()))?;
    let bind = async |a: SocketAddr| {
        TcpListener::bind(a)
            .await
            .map_err(|e| format!("can't listen on {a}: {}", e.kind()))
    };
    let (public, internal) = (
        bind(config.listen).await?,
        bind(config.internal_listen).await?,
    );
    log::info(
        "started",
        json!({"listen": config.listen.to_string(), "internal": config.internal_listen.to_string(),
               "version": env!("CARGO_PKG_VERSION")}),
    );
    let app = App::new(config, store);
    app.tidy();

    let cleaner = app.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(Duration::from_secs(10));
        loop {
            every.tick().await;
            cleaner.tidy();
        }
    });
    // Stays up while draining, so /readyz can report it.
    tokio::spawn(axum::serve(internal, http::internal(app.clone())).into_future());

    let (stop, mut stopped) = watch::channel(false);
    let mut term = unix::signal(unix::SignalKind::terminate()).map_err(|e| e.to_string())?;
    let mut int = unix::signal(unix::SignalKind::interrupt()).map_err(|e| e.to_string())?;
    let service = http::public(app.clone()).into_make_service_with_connect_info::<SocketAddr>();
    let server = tokio::spawn(
        axum::serve(public, service)
            .with_graceful_shutdown(async move {
                let _ = stopped.wait_for(|s| *s).await;
            })
            .into_future(),
    );
    tokio::select! { _ = term.recv() => {}, _ = int.recv() => {} }
    app.drain();
    let _ = stop.send(true);
    let finished = tokio::time::timeout(DRAIN_LIMIT, server).await.is_ok();
    log::info("stopped", json!({"finished_all_requests": finished}));
    Ok(())
}

async fn healthcheck() -> ExitCode {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let port = std::env::var("BOUND_INTERNAL_LISTEN")
        .ok()
        .and_then(|v| v.parse::<SocketAddr>().ok())
        .map_or(9090, |a| a.port());
    let check = async {
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .ok()?;
        s.write_all(b"GET /livez HTTP/1.0\r\n\r\n").await.ok()?;
        let mut head = [0u8; 12];
        s.read_exact(&mut head).await.ok()?;
        head.ends_with(b"200").then_some(())
    };
    match tokio::time::timeout(Duration::from_secs(3), check).await {
        Ok(Some(())) => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}
