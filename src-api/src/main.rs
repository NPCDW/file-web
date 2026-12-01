use std::env;
use std::io;
use std::sync::Arc;

use file_web::{App, router};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let executable = env::current_exe()?;
    let directory = executable.parent().ok_or("无法确定程序目录")?;
    let (app, address) = App::from_config(directory).map_err(|err| {
        io::Error::new(
            err.kind(),
            format!(
                "无法加载 {}: {err}",
                directory.join("config/config.yml").display()
            ),
        )
    })?;
    let app = Arc::new(app);
    let listener = tokio::net::TcpListener::bind(address).await?;
    eprintln!("file-web 正在监听 {}", listener.local_addr()?);
    axum::serve(listener, router(app))
        .with_graceful_shutdown(shutdown())
        .await?;
    Ok(())
}

async fn shutdown() {
    let mut terminate = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        .expect("register SIGTERM handler");
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {},
        _ = terminate.recv() => {},
    }
}
