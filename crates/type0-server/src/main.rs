//! Thin binary over `type0_server::run` (logic lives in lib.rs).

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,type0_server=debug".into()),
        )
        .init();

    type0_server::run(type0_server::Config::from_env()).await
}
