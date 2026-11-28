//! Demonstrates field constraints with `#[validate(...)]` rules.
use cfg_rs::*;

#[allow(dead_code)]
#[derive(Debug, FromConfig)]
#[config(prefix = "app")]
#[validate(custom = check_app)]
struct AppCfg {
    #[validate(range(min = 1, max = 65535))]
    port: u16,
    #[validate(length(min = 1, max = 64))]
    #[validate(bytes(min = 1, max = 64))]
    host: String,
    #[validate(regex = "^[a-z0-9_]+$")]
    user: String,
    #[validate(regex = "^[^@\\s]+@[^@\\s]+\\.[^@\\s]+$")]
    email: String,
    #[validate(custom = check_threads)]
    threads: usize,
    #[config(default = "balanced")]
    #[validate(one_of = ["fast", "balanced", "slow"])]
    mode: String,
    #[config(default = "64mb")]
    #[validate(size(min = "1kb", max = "1gb"))]
    cache: ByteSize,
    #[config(default = 1)]
    retries: usize,
}

fn check_threads(v: &usize) -> Result<(), String> {
    if *v == 0 {
        return Err("threads must be > 0".to_string());
    }
    Ok(())
}

fn check_app(cfg: &AppCfg) -> Result<(), String> {
    if cfg.retries > cfg.threads {
        return Err("retries must not exceed threads".to_string());
    }
    Ok(())
}

fn main() -> Result<(), ConfigError> {
    let cfg = Configuration::new()
        .register_kv("inline")
        .set("app.port", "8080")
        .set("app.host", "localhost")
        .set("app.user", "user_1")
        .set("app.email", "user@example.com")
        .set("app.threads", "2")
        .finish()?;

    let app: AppCfg = cfg.get_predefined()?;
    println!("{:?}", app);
    assert_eq!(app.mode, "balanced");
    assert_eq!(app.cache.as_bytes(), 64 * 1024 * 1024);
    assert_eq!(app.retries, 1);
    Ok(())
}
