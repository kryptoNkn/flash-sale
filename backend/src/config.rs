use std::env;
use std::net::{Ipv4Addr, SocketAddrV4};
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, PartialEq, Eq)]
pub struct Config {
    pub host: String,
    pub port: u16,
    pub database_url: String,
    pub customer_id: Uuid,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ConfigError {
    #[error("PORT must be a number from 1 to 65535, got {0}")]
    InvalidPort(String),
    #[error("DATABASE_URL is required")]
    MissingDatabaseUrl,
    #[error("HOST must be an IPv4 address, got {0}")]
    InvalidHost(String),
    #[error("CUSTOMER_ID is required")]
    MissingCustomerId,
    #[error("CUSTOMER_ID must be a UUID, got {0}")]
    InvalidCustomerId(String),
}

impl Config {
    pub fn from_env() -> Result<Self, ConfigError> {
        let host = env::var("HOST").unwrap_or_else(|_| "127.0.0.1".to_string());

        let port = match env::var("PORT") {
            Ok(value) => parse_port(&value)?,
            Err(_) => 3000,
        };

        let database_url = env::var("DATABASE_URL").map_err(|_| ConfigError::MissingDatabaseUrl)?;

        let customer_id = env::var("CUSTOMER_ID").map_err(|_| ConfigError::MissingCustomerId)?;
        let customer_id = Uuid::parse_str(&customer_id)
            .map_err(|_| ConfigError::InvalidCustomerId(customer_id))?;

        Ok(Self {
            host,
            port,
            database_url,
            customer_id,
        })
    }

    pub fn bind_addr(&self) -> Result<SocketAddrV4, ConfigError> {
        let ip: Ipv4Addr = self
            .host
            .parse()
            .map_err(|_| ConfigError::InvalidHost(self.host.clone()))?;
        Ok(SocketAddrV4::new(ip, self.port))
    }
}

fn parse_port(value: &str) -> Result<u16, ConfigError> {
    match value.parse::<u16>() {
        Ok(port) if port > 0 => Ok(port),
        _ => Err(ConfigError::InvalidPort(value.to_string())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_port_accepts_valid_port() {
        assert_eq!(parse_port("8080"), Ok(8080));
    }

    #[test]
    fn parse_port_rejects_zero_and_garbage() {
        assert!(parse_port("0").is_err());
        assert!(parse_port("abc").is_err());
        assert!(parse_port("70000").is_err());
    }
}
