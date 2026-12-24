//! Where a node gets show config: the Connect Worker in production, a fixed set in tests.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use async_trait::async_trait;
use connect_proto::{ShowConfig, ShowId};
use url::Url;

/// Show config for the shows a node mixes. Results are validated by the caller.
#[async_trait]
pub trait ShowSource: Send + Sync {
    async fn config(&self, show: &ShowId) -> Result<ShowConfig>;
    async fn version(&self, show: &ShowId) -> Result<u64>;
}

/// Largest config body accepted (128 channels, 100 members with all assigns is well under this).
const MAX_CONFIG_BYTES: usize = 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(5);

/// `{worker}/internal/shows/{show}/{leaf}`.
pub(crate) fn internal_url(worker_url: &Url, show: &ShowId, leaf: &str) -> Result<Url> {
    // Show ids are base64url-shaped (checked in the join token), but never trust that here.
    if show.is_empty()
        || !show
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        bail!("bad show id");
    }
    let mut u = worker_url.clone();
    u.path_segments_mut()
        .map_err(|_| anyhow::anyhow!("worker url cannot be a base"))?
        .pop_if_empty()
        .extend(["internal", "shows", show.as_str(), leaf]);
    Ok(u)
}

/// `GET {worker}/internal/shows/{id}/config` and `/version` with the node secret.
pub struct HttpShowSource {
    worker_url: Url,
    node_secret: String,
    client: reqwest::Client,
}

impl HttpShowSource {
    pub fn new(worker_url: Url, node_secret: String) -> Result<HttpShowSource> {
        crate::config::check_secure_url("worker url", &worker_url)?;
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(TIMEOUT)
            .https_only(worker_url.scheme() == "https")
            .no_proxy()
            .build()?;
        Ok(HttpShowSource {
            worker_url,
            node_secret,
            client,
        })
    }

    fn url(&self, show: &ShowId, leaf: &str) -> Result<Url> {
        internal_url(&self.worker_url, show, leaf)
    }

    async fn get(&self, url: Url) -> Result<Vec<u8>> {
        let mut res = self
            .client
            .get(url.clone())
            .bearer_auth(&self.node_secret)
            .header(reqwest::header::ACCEPT, "application/json")
            .send()
            .await
            .with_context(|| format!("GET {url}"))?;
        if res.status() != reqwest::StatusCode::OK {
            bail!("GET {url}: {}", res.status());
        }
        let mut body = Vec::new();
        while let Some(chunk) = res.chunk().await? {
            if body.len() + chunk.len() > MAX_CONFIG_BYTES {
                bail!("GET {url}: body over {MAX_CONFIG_BYTES} bytes");
            }
            body.extend_from_slice(&chunk);
        }
        Ok(body)
    }
}

#[async_trait]
impl ShowSource for HttpShowSource {
    async fn config(&self, show: &ShowId) -> Result<ShowConfig> {
        let body = self.get(self.url(show, "config")?).await?;
        let cfg: ShowConfig = serde_json::from_slice(&body).context("show config json")?;
        if &cfg.show != show {
            bail!(
                "worker answered config for show {} when asked for {show}",
                cfg.show
            );
        }
        Ok(cfg)
    }

    async fn version(&self, show: &ShowId) -> Result<u64> {
        #[derive(serde::Deserialize)]
        struct V {
            version: u64,
        }
        let body = self.get(self.url(show, "version")?).await?;
        Ok(serde_json::from_slice::<V>(&body)
            .context("show version json")?
            .version)
    }
}

/// A fixed set of shows (tests). [`StaticShowSource::set`] replaces one, as an admin edit would.
#[derive(Default)]
pub struct StaticShowSource {
    shows: Mutex<HashMap<ShowId, ShowConfig>>,
}

impl StaticShowSource {
    pub fn new(shows: Vec<ShowConfig>) -> StaticShowSource {
        StaticShowSource {
            shows: Mutex::new(shows.into_iter().map(|c| (c.show.clone(), c)).collect()),
        }
    }

    pub fn set(&self, cfg: ShowConfig) {
        self.shows.lock().unwrap().insert(cfg.show.clone(), cfg);
    }
}

#[async_trait]
impl ShowSource for StaticShowSource {
    async fn config(&self, show: &ShowId) -> Result<ShowConfig> {
        self.shows
            .lock()
            .unwrap()
            .get(show)
            .cloned()
            .with_context(|| format!("no show {show}"))
    }

    async fn version(&self, show: &ShowId) -> Result<u64> {
        Ok(self.config(show).await?.version)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls() {
        let s = HttpShowSource::new("https://connect.corevideo.io".parse().unwrap(), "x".into())
            .unwrap();
        assert_eq!(
            s.url(&"s_abc".into(), "config").unwrap().as_str(),
            "https://connect.corevideo.io/internal/shows/s_abc/config"
        );
        let s =
            HttpShowSource::new("https://w.example/base/".parse().unwrap(), "x".into()).unwrap();
        assert_eq!(
            s.url(&"s_abc".into(), "version").unwrap().as_str(),
            "https://w.example/base/internal/shows/s_abc/version"
        );
        assert!(s.url(&"../x".into(), "config").is_err());
        assert!(HttpShowSource::new("http://w.example".parse().unwrap(), "x".into()).is_err());
    }
}
