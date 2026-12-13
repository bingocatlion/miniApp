//! Runs the production device-session routes against an isolated Web IM acceptance database.

use actix_web::{web, App, HttpResponse, HttpServer};
use diesel::{
    r2d2::{ConnectionManager, Pool},
    PgConnection,
};
use mp_server::{
    surfaces::device_session::{self, DeviceSessionVerifier},
    worker::SystemClock,
};
use reqwest::Url;
use std::{env, io, net::SocketAddrV4, sync::Arc};

/// Keeps the acceptance authority on the labelled loopback fixture's disposable database.
fn fixture_database() -> io::Result<String> {
    let raw = env::var("WEB_IM_AUTH_DATABASE_URL")
        .map_err(|_| io::Error::other("missing acceptance database"))?;
    let url = Url::parse(&raw).map_err(|_| io::Error::other("invalid acceptance database"))?;
    if !matches!(url.scheme(), "postgres" | "postgresql")
        || url.host_str() != Some("127.0.0.1")
        || !url.path().starts_with("/web_im_browser_")
        || !url.username().starts_with("web_im_device_auth_")
    {
        return Err(io::Error::other(
            "expected restricted loopback acceptance database",
        ));
    }
    Ok(raw)
}

/// Serves the Auth device router with the same verifier and clock used by the full service.
#[actix_web::main]
async fn main() -> io::Result<()> {
    let listener = env::var("WEB_IM_AUTH_LISTEN")
        .ok()
        .and_then(|raw| raw.parse::<SocketAddrV4>().ok())
        .filter(|address| address.ip().is_loopback())
        .ok_or_else(|| io::Error::other("expected an IPv4 loopback listener"))?;
    let manager = ConnectionManager::<PgConnection>::new(fixture_database()?);
    let pool = Pool::builder()
        .max_size(2)
        .build(manager)
        .map_err(io::Error::other)?;
    let verifier = web::Data::new(DeviceSessionVerifier::new(pool, Arc::new(SystemClock)));
    HttpServer::new(move || {
        App::new()
            .app_data(verifier.clone())
            .configure(|cfg| device_session::mount(cfg, ""))
            .route("/api/v1/health/live", web::get().to(HttpResponse::Ok))
    })
    .workers(1)
    .bind(listener)?
    .run()
    .await
}
