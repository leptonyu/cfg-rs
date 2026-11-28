//! Demonstrates automatic wrapper unwrapping with `#[config(as_type = "...")]`.
//!
//! The wrapper types are parsed through their own `FromConfig` implementation
//! and then unwrapped, so the fields below hold plain values.
use cfg_rs::*;

/// A newtype that validates the value while parsing. The unwrapping side is
/// derived, the validating `FromConfig` implementation stays manual.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ConfigUnwrap)]
struct Port(u16);

impl FromConfig for Port {
    fn from_config(
        context: &mut ConfigContext<'_>,
        value: Option<ConfigValue<'_>>,
    ) -> Result<Self, ConfigError> {
        let port = <u16 as FromConfig>::from_config(context, value)?;
        if port == 0 {
            return Err(ConfigError::ConfigParseError(
                context.current_key(),
                "port must be greater than zero".to_string(),
            ));
        }
        Ok(Port(port))
    }
}

/// A plain newtype: both parsing and unwrapping are derived.
#[derive(Debug, Clone, Copy, PartialEq, Eq, FromConfig, ConfigUnwrap)]
struct RawPort(u16);

#[derive(Debug, FromConfig)]
#[config(prefix = "app")]
struct AppCfg {
    #[config(as_type = "Port")]
    #[validate(range(min = 1, max = 65535))]
    port: u16,

    #[config(as_type = "RawPort")]
    raw_port: u16,

    #[config(as_type = "Option<Port>")]
    admin_port: Option<u16>,

    #[config(as_type = "Vec<Port>")]
    extra_ports: Vec<u16>,

    /// `FromStrHolder<V>` is a ready-made wrapper for any `FromStr` type.
    #[config(as_type = "FromStrHolder<std::net::SocketAddr>")]
    listen: std::net::SocketAddr,
}

fn main() -> Result<(), ConfigError> {
    let config = Configuration::new()
        .register_kv("inline")
        .set("app.port", "8080")
        .set("app.raw_port", "8080")
        .set("app.admin_port", "9090")
        .set("app.extra_ports[0]", "8081")
        .set("app.extra_ports[1]", "8082")
        .set("app.listen", "127.0.0.1:8080")
        .finish()?;

    let app: AppCfg = config.get_predefined()?;
    println!("{:?}", app);

    assert_eq!(app.port, 8080);
    assert_eq!(app.raw_port, 8080);
    assert_eq!(app.admin_port, Some(9090));
    assert_eq!(app.extra_ports, vec![8081, 8082]);
    assert_eq!(app.listen, "127.0.0.1:8080".parse().unwrap());
    Ok(())
}
