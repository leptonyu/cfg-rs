//! Convert a `clap` CLI into configuration values.
//!
//! Run with:
//!
//! ```text
//! cargo run --example cli --features toml -- --port=9090 --max-connections=8 --verbose
//! ```

use cfg_rs::source::{ConfigSource, ConfigSourceBuilder};
use cfg_rs::*;
use clap::Parser;

#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// HTTP port.
    #[arg(long)]
    port: Option<u16>,

    /// Maximum number of worker connections.
    #[arg(long)]
    max_connections: Option<usize>,

    /// Enable verbose logging.
    #[arg(long)]
    verbose: bool,

    /// Application name.
    #[arg(long)]
    name: Option<String>,
}

impl ConfigSource for Cli {
    fn name(&self) -> &str {
        "clap"
    }

    fn load(&self, out: &mut ConfigSourceBuilder<'_>) -> Result<(), ConfigError> {
        if let Some(port) = self.port {
            out.set("app.port", port);
        }
        if let Some(max_connections) = self.max_connections {
            out.set("app.max_connections", max_connections);
        }
        if self.verbose {
            out.set("app.verbose", true);
        }
        if let Some(name) = &self.name {
            out.set("app.name", name.to_owned());
        }
        Ok(())
    }
}

#[allow(dead_code)]
#[derive(Debug, FromConfig)]
#[config(prefix = "app")]
struct AppCfg {
    #[config(default = 8080)]
    port: u16,
    #[config(default = 4)]
    max_connections: usize,
    #[config(default = false)]
    verbose: bool,
    #[config(default = "demo")]
    name: String,
}

fn main() -> Result<(), ConfigError> {
    let cli = Cli::parse();
    let config = Configuration::builder()
        .source(cli)
        .optional_file("app.toml")
        .build()?;
    let app: AppCfg = config.get_predefined()?;
    println!("{app:#?}");
    Ok(())
}
