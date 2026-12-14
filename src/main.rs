//! merlin — Evolution-API style WhatsApp gateway in Rust.
//!
//! HTTP: ntex (thread-per-core workers). WhatsApp: whatsapp-rust on a separate
//! multi-thread Tokio runtime. Dashboard: Inertia.js protocol.

#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

mod config;
mod http;
mod kv;
mod telemetry;
mod wa;
mod webhook;

use http::{api, dashboard};
use ntex::SharedCfg;
use ntex::web::{App, HttpServer};

fn main() -> std::io::Result<()> {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();
    let cfg = config::Config::from_env();

    // Bind before touching WhatsApp sessions: a second copy must fail here,
    // not after it has already reconnected the same SQLite sessions.
    let listener = std::net::TcpListener::bind(&cfg.bind).map_err(|e| {
        log::error!(
            "cannot bind {}: {e}. Another merlin is probably running (lsof -i :{}), or set MERLIN_BIND.",
            cfg.bind,
            cfg.bind.rsplit(':').next().unwrap_or("8080")
        );
        e
    })?;

    // Dedicated runtime for WhatsApp sockets, crypto and webhooks.
    let wa_rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(cfg.wa_threads)
        .thread_name("wa")
        .enable_all()
        .build()?;
    let tel = std::sync::Arc::new(telemetry::Telemetry::new());
    tel.spawn_sampler(wa_rt.handle());
    let webhooks =
        webhook::Webhooks::start(wa_rt.handle(), cfg.wa_threads * 2, 65_536, tel.clone());
    let manager = wa::Manager::new(
        wa_rt.handle().clone(),
        cfg.data_dir.clone(),
        webhooks,
        cfg.global_webhook.clone(),
        cfg.webhook_secret.clone(),
        tel,
        cfg.policy.clone(),
    );
    wa_rt.block_on(manager.restore());

    let dir = http::dashboard::assets_dir();
    let assets = http::dashboard::Assets::load(&dir);
    let version = if cfg.asset_version.is_empty() {
        assets.content_version()
    } else {
        cfg.asset_version.clone()
    };
    log::info!("assets from {} (version {version})", dir.display());

    http::init(http::AppState {
        api_key: cfg.api_key.clone(),
        manager,
        inertia: http::inertia::Inertia::new(&version, "Merlin"),
        assets,
        limiter: http::limiter::Limiter::new(cfg.rate_per_min, cfg.rate_burst),
        auth_fail: http::limiter::Limiter::new(cfg.auth_fail_per_min, 10),
        trusted_proxies: cfg.trusted_proxies.clone(),
    });

    log::info!("merlin listening on {}", cfg.bind);
    let workers = cfg.workers;
    ntex::rt::System::new("merlin", ntex::rt::DefaultRuntime).block_on(async move {
        HttpServer::new(async move |_| {
            App::new()
                .service((
                    api::create,
                    api::fetch,
                    api::connect,
                    api::connection_state,
                    api::restart,
                    api::instance_logout,
                    api::instance_delete,
                    api::send_text,
                    api::send_buttons,
                    api::send_list,
                    api::send_poll,
                    api::send_location,
                    api::send_contact,
                    api::send_reaction,
                    api::send_media,
                    api::send_audio,
                ))
                .service((
                    api::send_batch,
                    api::batch_list,
                    api::batch_get,
                    api::batch_cancel,
                    api::optout_list,
                    api::optout_add,
                    api::optout_remove,
                    api::metrics,
                    api::logs,
                ))
                .service((
                    dashboard::asset,
                    dashboard::dashboard_home,
                    dashboard::login_page,
                    dashboard::dashboard_login,
                    dashboard::dashboard_logout,
                    dashboard::docs,
                    dashboard::logs_page,
                    dashboard::batches_page,
                ))
        })
        .listen(listener, SharedCfg::new("merlin"))?
        .workers(workers)
        .run()
        .await
    })
}
