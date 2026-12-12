//! Talks to a running instance (GUI or daemon) over its local HTTP API.

use std::time::Duration;

use anyhow::{Context, bail};
use serde_json::{Value, json};

use crate::localuser;
use crate::settings::{APP_ID, Settings};
use crate::web::CSRF_HEADER;

pub struct Client {
    http: reqwest::Client,
    port: u16,
    base: String,
    auth: Option<(String, String)>,
}

impl Client {
    pub fn new(settings: &Settings) -> anyhow::Result<Self> {
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(Duration::from_secs(30))
                .no_proxy()
                .build()?,
            port: settings.rpc_port,
            base: format!("http://127.0.0.1:{}", settings.rpc_port),
            auth: (!settings.rpc_password.is_empty())
                .then(|| (settings.rpc_username.clone(), settings.rpc_password.clone())),
        })
    }

    fn req(&self, method: reqwest::Method, path: &str) -> reqwest::RequestBuilder {
        let mut r = self
            .http
            .request(method, format!("{}{}", self.base, path))
            .header(CSRF_HEADER, concat!(env!("CARGO_PKG_NAME"), "-cli"));
        if let Some((u, p)) = &self.auth {
            r = r.basic_auth(u, Some(p));
        }
        r
    }

    /// Is the port held by a program of another user? Another user could start
    /// a program on our port first to collect commands and the password, so
    /// never talk to it.
    fn port_taken_by_other_user(&self) -> bool {
        let Some(me) = localuser::my_uid() else {
            return false;
        };
        localuser::listener_owners(self.port)
            .iter()
            .any(|&owner| owner != me)
    }

    async fn send(&self, r: reqwest::RequestBuilder) -> anyhow::Result<Value> {
        if self.port_taken_by_other_user() {
            bail!(
                "port {} is used by a program of another user; not sending it anything. \
                 Pick another port in Preferences → Remote",
                self.port
            );
        }
        let resp = r.send().await.with_context(|| {
            format!("no running instance found; start the app or `{APP_ID} daemon` first")
        })?;
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            let msg = body
                .get("error")
                .and_then(|v| v.as_str())
                .unwrap_or("request failed");
            bail!("{status}: {msg}");
        }
        Ok(body)
    }

    /// Is an instance listening? Uses a short timeout.
    pub async fn is_running(&self) -> bool {
        if self.port_taken_by_other_user() {
            return false;
        }
        self.req(reqwest::Method::GET, "/api/session")
            .timeout(Duration::from_millis(800))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success() || r.status().as_u16() == 401)
    }

    pub async fn get(&self, path: &str) -> anyhow::Result<Value> {
        self.send(self.req(reqwest::Method::GET, path)).await
    }

    pub async fn post(&self, path: &str, body: Value) -> anyhow::Result<Value> {
        self.send(self.req(reqwest::Method::POST, path).json(&body))
            .await
    }

    /// Add magnet links, URLs, or local .torrent paths. Local files are uploaded
    /// as bytes, so the running instance never reads paths given here. With
    /// `delete_files`, each uploaded .torrent file is deleted once it is added.
    pub async fn add(
        &self,
        items: &[String],
        paused: Option<bool>,
        delete_files: bool,
    ) -> anyhow::Result<()> {
        let mut uris = Vec::new();
        for item in items {
            let path = std::path::Path::new(item.strip_prefix("file://").unwrap_or(item));
            if path.is_file() {
                let bytes = std::fs::read(path)
                    .with_context(|| format!("error reading {}", path.display()))?;
                let mut url = "/api/torrents/upload".to_owned();
                if let Some(p) = paused {
                    url.push_str(&format!("?paused={p}"));
                }
                self.send(
                    self.req(reqwest::Method::POST, &url)
                        .header("content-type", "application/x-bittorrent")
                        .body(bytes),
                )
                .await
                .with_context(|| format!("error adding {}", path.display()))?;
                let is_torrent = path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("torrent"));
                if delete_files
                    && is_torrent
                    && let Err(e) = std::fs::remove_file(path)
                {
                    eprintln!("Added, but could not delete {}: {e}", path.display());
                }
            } else {
                uris.push(item.clone());
            }
        }
        if !uris.is_empty() {
            self.post(
                "/api/torrents/add",
                json!({ "uris": uris, "paused": paused }),
            )
            .await?;
        }
        Ok(())
    }

    /// Hand items to a running GUI, which shows its "add" dialog for them.
    pub async fn forward_to_gui(&self, items: &[String]) -> anyhow::Result<()> {
        let uris: Vec<String> = items.iter().map(|i| crate::absolutize(i)).collect();
        self.post(
            "/api/torrents/add",
            json!({ "uris": uris, "interactive": true }),
        )
        .await?;
        Ok(())
    }

    pub async fn action(&self, ids: &[String], action: &str) -> anyhow::Result<()> {
        let ids = if ids.iter().any(|i| i == "all") {
            json!("all")
        } else {
            let parsed: Result<Vec<usize>, _> = ids.iter().map(|i| i.parse::<usize>()).collect();
            json!(parsed.context("ids must be numbers (see `list`) or `all`")?)
        };
        self.post(
            "/api/torrents/action",
            json!({ "ids": ids, "action": action }),
        )
        .await?;
        Ok(())
    }
}
