//! Outbound, TLS-authenticated transport for the opted-in SYSTEM host.
//! This bypasses the PC client's local HTTP forwarding plane. Its ordinary
//! device credential proves the login, but a separately provisioned secret
//! authorizes the relay itself and never enters the PC's registrations.
use super::lock_screen::update;
use crate::agent::network::Connection;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use std::{path::PathBuf, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt, DuplexStream},
    sync::mpsc,
    task::JoinSet,
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{
        handshake::derive_accept_key,
        protocol::{Message, Role, WebSocketConfig},
    },
};
use tokio_util::sync::CancellationToken;

const PROTOCOL: &str = "lightos-windows-consent.v1";
const KEY: &str = "X-LightOS-Consent-Key";
const HOST_AUTH: &str = "X-LightOS-Consent-Host-Auth";
const WIRE_LIMIT: usize = 64 * 1024;

pub struct Listener(pub(super) mpsc::Receiver<DuplexStream>);

impl axum::serve::Listener for Listener {
    type Io = DuplexStream;
    type Addr = ();

    async fn accept(&mut self) -> (Self::Io, Self::Addr) {
        if let Some(stream) = self.0.recv().await {
            (stream, ())
        } else {
            // Axum selects its shutdown signal independently of admission.
            std::future::pending().await
        }
    }

    fn local_addr(&self) -> std::io::Result<Self::Addr> {
        Ok(())
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Authority {
    pub(super) manager: String,
    id: String,
    identity: String,
    config: PathBuf,
    key: String,
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .no_proxy()
        .http1_only()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(8))
        .build()?)
}

impl Authority {
    pub(super) async fn prepare(config: PathBuf, previous: Option<&Self>) -> Result<Self> {
        let client = client()?;
        let active = Connection::discover(&config, &client).await?;
        if let Some(existing) = previous {
            existing.check(&active)?;
            return Ok(existing.clone());
        }
        Ok(Self {
            manager: active.catalog,
            id: active.id,
            identity: active.identity,
            config,
            key: format!(
                "{:032x}{:032x}",
                rand::random::<u128>(),
                rand::random::<u128>()
            ),
        })
    }

    fn check(&self, active: &Connection) -> Result<()> {
        ensure!(
            active.id == self.id
                && active.identity == self.identity
                && active.catalog == self.manager,
            "the active Lazycat device login differs from the locally approved connection"
        );
        Ok(())
    }

    fn request(
        &self,
        client: &reqwest::Client,
        active: &Connection,
        method: reqwest::Method,
        mode: &str,
    ) -> reqwest::RequestBuilder {
        client
            .request(
                method,
                format!("{}/api/windows-consent/{}/{mode}", self.manager, self.id),
            )
            .header("Lzc-Auth-Token", &active.token)
            .header("Cookie", format!("Lzc-Auth-Token={}", active.token))
            .header("X-HC-Device-ID", &active.device)
            .header("X-LightOS-Service-Revision", update::REVISION.to_string())
            .header(KEY, &self.key)
    }

    pub(super) async fn enrollment(&self, enroll: bool, allow_embedded_vdd: bool) -> Result<()> {
        let client = client()?;
        let active = Connection::discover(&self.config, &client).await?;
        self.check(&active)?;
        let mode = if enroll { "pair" } else { "unpair" };
        let reply = self
            .request(&client, &active, reqwest::Method::POST, mode)
            .json(&serde_json::json!({"allow_embedded_vdd": allow_embedded_vdd}))
            .send()
            .await?;
        ensure!(
            reply.status() == reqwest::StatusCode::NO_CONTENT,
            "Windows approval could not be saved on the active microserver ({})",
            reply.status()
        );
        Ok(())
    }

    async fn service_update(&self, client: &reqwest::Client, active: &Connection) -> Result<()> {
        if !update::ready() {
            return Ok(());
        }
        let mut response = self
            .request(client, active, reqwest::Method::GET, "update")
            .timeout(Duration::from_secs(60))
            .send()
            .await?;
        if response.status() != reqwest::StatusCode::OK {
            return Ok(());
        }
        let mut data = Vec::new();
        while let Some(chunk) = response.chunk().await? {
            ensure!(
                chunk.len() <= update::LIMIT - data.len(),
                "oversize Windows update"
            );
            data.extend_from_slice(&chunk);
        }
        let revision = update::verify(&data)?;
        if !update::ready() {
            return Ok(());
        }
        // The manager rechecks the paired device, installed runtime and idle
        // state after the potentially lengthy download, before admitting it.
        let admission = self
            .request(client, active, reqwest::Method::POST, "update")
            .header("X-LightOS-Service-Target", revision.to_string())
            .send()
            .await?;
        if admission.status() == reqwest::StatusCode::ACCEPTED {
            tokio::task::spawn_blocking(move || update::stage(&data)).await??;
        }
        Ok(())
    }

    pub(super) async fn run(
        self,
        host: mpsc::Sender<DuplexStream>,
        password: String,
        stop: CancellationToken,
    ) -> Result<()> {
        let client = client()?;
        let mut workers = JoinSet::new();
        let mut active_token = String::new();
        let mut present = false;
        loop {
            let path = self.config.clone();
            let discovery = tokio::select! {
                _ = stop.cancelled() => break,
                result = async {
                    let config=tokio::task::spawn_blocking(move || super::read_console_client_config(&path)).await??;
                    Connection::discover_from_config(&config, &client).await
                } => result,
            };
            match discovery {
                Ok(active) if self.check(&active).is_ok() => {
                    if !present || active_token != active.token {
                        workers.abort_all();
                        active_token = active.token.clone();
                        present = true;
                        if update::enabled() {
                            let (this, client, active) =
                                (self.clone(), client.clone(), active.clone());
                            workers.spawn(async move {
                                tokio::time::sleep(Duration::from_secs(10)).await;
                                while update::enabled() {
                                    if let Err(error) = this.service_update(&client, &active).await
                                    {
                                        super::lock_screen::event_warning(
                                            windows::core::w!("LightOSRemoteDesktopLockScreen"),
                                            "Check signed Windows service update",
                                            &error,
                                        );
                                    }
                                    tokio::time::sleep(Duration::from_secs(120)).await;
                                }
                            });
                        }
                        // At most one viewer owns input. The other small slots
                        // carry page assets and cursor requests without TCP mux.
                        for slot in 0..8 {
                            let (this, client, active, password, host) = (
                                self.clone(),
                                client.clone(),
                                active.clone(),
                                password.clone(),
                                host.clone(),
                            );
                            workers.spawn(async move {
                                tokio::time::sleep(Duration::from_millis(slot * 75)).await;
                                loop {
                                    let _ = this.forward(&client, &active, &host, &password).await;
                                    tokio::time::sleep(Duration::from_millis(750 + slot * 73))
                                        .await;
                                }
                            });
                        }
                    }
                }
                _ => {
                    workers.abort_all();
                    active_token.clear();
                    present = false;
                }
            }
            while workers.try_join_next().is_some() {}
            tokio::select! { _=stop.cancelled()=>break, _=tokio::time::sleep(Duration::from_secs(4))=>{} }
        }
        workers.shutdown().await;
        Ok(())
    }

    async fn forward(
        &self,
        client: &reqwest::Client,
        active: &Connection,
        host: &mpsc::Sender<DuplexStream>,
        password: &str,
    ) -> Result<()> {
        let key = STANDARD.encode(rand::random::<[u8; 16]>());
        let accept = derive_accept_key(key.as_bytes());
        let response = self
            .request(client, active, reqwest::Method::GET, "relay")
            .header(HOST_AUTH, password)
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", key)
            .header("Sec-WebSocket-Protocol", PROTOCOL)
            .send()
            .await?;
        ensure!(
            response.status() == reqwest::StatusCode::SWITCHING_PROTOCOLS
                && response
                    .headers()
                    .get("Sec-WebSocket-Accept")
                    .is_some_and(|v| v.as_bytes() == accept.as_bytes())
                && response
                    .headers()
                    .get("Sec-WebSocket-Protocol")
                    .is_some_and(|v| v.as_bytes() == PROTOCOL.as_bytes()),
            "microserver did not accept the protected desktop relay"
        );
        let upgraded = response.upgrade().await?;
        let settings = WebSocketConfig::default()
            .max_frame_size(Some(WIRE_LIMIT))
            .max_message_size(Some(WIRE_LIMIT));
        let mut socket =
            WebSocketStream::from_raw_socket(upgraded, Role::Client, Some(settings)).await;
        let first = loop {
            match socket
                .next()
                .await
                .transpose()?
                .context("relay ended before desktop admission")?
            {
                Message::Binary(bytes) => break bytes,
                Message::Ping(_) | Message::Pong(_) => {
                    socket.flush().await?;
                }
                _ => return Ok(()),
            }
        };
        // No local socket can be reached or replaced by an interactive user.
        let (mut local, peer) = tokio::io::duplex(WIRE_LIMIT);
        host.send(peer)
            .await
            .context("protected desktop stopped accepting connections")?;
        local.write_all(&first).await?;
        let mut data = vec![0; 16 * 1024];
        loop {
            tokio::select! {
                incoming=socket.next()=> match incoming.transpose()? {
                    Some(Message::Binary(data))=>local.write_all(&data).await?,
                    Some(Message::Ping(_)|Message::Pong(_))=>socket.flush().await?,
                    _=>break,
                },
                read=local.read(&mut data)=> {
                    let count=read?;
                    if count==0 {break;}
                    socket.send(Message::Binary(bytes::Bytes::copy_from_slice(&data[..count]))).await?;
                }
            }
        }
        Ok(())
    }
}
