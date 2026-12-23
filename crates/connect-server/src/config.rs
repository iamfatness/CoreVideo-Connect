//! Node configuration from the environment.

use std::net::{IpAddr, SocketAddr};

use anyhow::{Context, Result, bail};
use url::Url;

/// Everything a node needs to run. [`ServerConfig::from_env`] reads it in production.
#[derive(Clone, Debug)]
pub struct ServerConfig {
    /// WebSocket control, health and `/internal/*`. Plain HTTP, so loopback only: TLS terminates in
    /// front of the node (Caddy on cloud nodes); the node refuses any other bind.
    pub http_addr: SocketAddr,
    /// The one UDP socket every session's media uses.
    pub udp_addr: SocketAddr,
    /// Address put in the ICE host candidate (the instance's public IP).
    pub public_ip: IpAddr,
    /// The Connect Worker (`https://connect.corevideo.io`): show config and node reports.
    pub worker_url: Url,
    /// Bearer secret for the Worker's `/internal/*` and this node's `/internal/drain|undrain`.
    pub node_secret: String,
    /// Connect JWKS (`{worker}/.well-known/jwks.json`).
    pub jwks_url: Url,
    /// Expected join-token issuer.
    pub iss: String,
    /// Capacity manager identity. Unset (local dev, tests): no reports, drain endpoints disabled.
    pub node_id: Option<String>,
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

fn required(name: &str) -> Result<String> {
    var(name).with_context(|| format!("{name} is required"))
}

/// `https`, or `http` to a loopback host only (local dev): a node secret or a trust anchor must
/// never cross a network in the clear.
pub(crate) fn check_secure_url(name: &str, u: &Url) -> Result<()> {
    let loopback = match u.host() {
        Some(url::Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
        Some(url::Host::Ipv4(a)) => a.is_loopback(),
        Some(url::Host::Ipv6(a)) => a.is_loopback(),
        None => bail!("{name} has no host"),
    };
    match u.scheme() {
        "https" => Ok(()),
        "http" if loopback => Ok(()),
        s => bail!("{name} must be https (plain http only to loopback), got {s}://"),
    }
}

impl ServerConfig {
    pub fn from_env() -> Result<ServerConfig> {
        let http_addr = var("CONNECT_HTTP_ADDR")
            .unwrap_or_else(|| "127.0.0.1:8080".into())
            .parse()
            .context("CONNECT_HTTP_ADDR")?;
        let udp_addr = var("CONNECT_UDP_ADDR")
            .unwrap_or_else(|| "0.0.0.0:40000".into())
            .parse()
            .context("CONNECT_UDP_ADDR")?;
        let public_ip = required("CONNECT_PUBLIC_IP")?
            .parse()
            .context("CONNECT_PUBLIC_IP")?;
        let worker_url: Url = required("CONNECT_WORKER_URL")?
            .parse()
            .context("CONNECT_WORKER_URL")?;
        let jwks_url: Url = required("CONNECT_JWKS_URL")?
            .parse()
            .context("CONNECT_JWKS_URL")?;
        let cfg = ServerConfig {
            http_addr,
            udp_addr,
            public_ip,
            worker_url,
            node_secret: required("CONNECT_NODE_SECRET")?,
            jwks_url,
            iss: var("CONNECT_ISS").unwrap_or_else(|| connect_auth::CONNECT_ISS.into()),
            node_id: var("CONNECT_NODE_ID"),
        };
        cfg.check()?;
        Ok(cfg)
    }

    /// The checks `run` repeats before binding anything.
    pub(crate) fn check(&self) -> Result<()> {
        if !self.http_addr.ip().is_loopback() {
            bail!(
                "refusing plain WebSocket on non-loopback address {}: bind loopback and terminate TLS in front",
                self.http_addr
            );
        }
        if self.public_ip.is_unspecified() {
            bail!(
                "CONNECT_PUBLIC_IP must be a real address, not {}",
                self.public_ip
            );
        }
        check_secure_url("CONNECT_WORKER_URL", &self.worker_url)?;
        check_secure_url("CONNECT_JWKS_URL", &self.jwks_url)?;
        if self.node_id.is_some() && self.node_secret.len() < 16 {
            bail!("CONNECT_NODE_SECRET is too short for a capacity-managed node");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> ServerConfig {
        ServerConfig {
            http_addr: "127.0.0.1:8080".parse().unwrap(),
            udp_addr: "0.0.0.0:40000".parse().unwrap(),
            public_ip: "203.0.113.7".parse().unwrap(),
            worker_url: "https://connect.corevideo.io".parse().unwrap(),
            node_secret: "0123456789abcdef0123".into(),
            jwks_url: "https://connect.corevideo.io/.well-known/jwks.json"
                .parse()
                .unwrap(),
            iss: connect_auth::CONNECT_ISS.into(),
            node_id: Some("n_1".into()),
        }
    }

    #[test]
    fn checks() {
        assert!(cfg().check().is_ok());
        let mut c = cfg();
        c.http_addr = "0.0.0.0:8080".parse().unwrap();
        assert!(c.check().unwrap_err().to_string().contains("loopback"));
        let mut c = cfg();
        c.worker_url = "http://connect.corevideo.io".parse().unwrap();
        assert!(c.check().is_err());
        let mut c = cfg();
        c.worker_url = "http://127.0.0.1:8787".parse().unwrap();
        assert!(c.check().is_ok());
        let mut c = cfg();
        c.jwks_url = "http://10.0.0.1/jwks.json".parse().unwrap();
        assert!(c.check().is_err());
        let mut c = cfg();
        c.public_ip = "0.0.0.0".parse().unwrap();
        assert!(c.check().is_err());
        let mut c = cfg();
        c.node_secret = "short".into();
        assert!(c.check().is_err());
    }
}
