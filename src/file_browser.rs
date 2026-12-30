//! Read-only, controller-scoped browsing. A selection names a row in the
//! current listing. Paths and open files never come from another connection.
use crate::{
    cursor::FileLease,
    downloads::{self, Offer},
    files,
};
use anyhow::{Context, Result, ensure};
use axum::extract::ws::{Message, WebSocket};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    path::PathBuf,
    time::{Duration, SystemTime},
};
use tokio::time::timeout;

const PAGE: usize = 200;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Home,
    Roots,
    Up,
    Refresh,
    Page { listing: u64, page: usize },
    Open { listing: u64, index: usize },
    Download { listing: u64, index: usize },
    Read { offer: u64, offset: u64 },
    Cancel,
}

#[derive(Serialize)]
struct Item {
    name: String,
    folder: bool,
    size: u64,
    #[serde(skip)]
    modified: Option<SystemTime>,
}

struct Listing {
    id: u64,
    directory: Option<PathBuf>, // None is the Windows drive picker
    items: Vec<Item>,
}

impl Listing {
    fn load(directory: Option<PathBuf>) -> Result<Self> {
        let mut items = Vec::new();
        if let Some(path) = &directory {
            files::check_directory(path)?;
            for child in path.read_dir()?.flatten() {
                let Ok(name) = child.file_name().into_string() else {
                    continue;
                };
                if !downloads::valid_name(&name) || name.starts_with(".lazycat-upload-") {
                    continue;
                }
                #[cfg(unix)]
                if !files::local(&child.path()) {
                    continue;
                }
                let Ok(meta) = child.metadata() else { continue };
                if files::link(&meta) || !(meta.is_dir() || meta.is_file()) {
                    continue;
                }
                ensure!(items.len() < 100_000, "folder too large");
                items.push(Item {
                    name,
                    folder: meta.is_dir(),
                    size: meta.len(),
                    modified: meta.modified().ok(),
                });
            }
            items.sort_by_cached_key(|item| (!item.folder, item.name.to_lowercase()));
        } else {
            #[cfg(windows)]
            {
                let drives = unsafe { windows::Win32::Storage::FileSystem::GetLogicalDrives() };
                for letter in b'A'..=b'Z' {
                    if drives & (1 << (letter - b'A')) != 0 && files::local_drive(letter) {
                        items.push(Item {
                            name: format!("{}:\\", letter as char),
                            folder: true,
                            size: 0,
                            modified: None,
                        });
                    }
                }
            }
        }
        Ok(Self {
            id: rand::random::<u64>() >> 12,
            directory,
            items,
        })
    }

    fn page(&self, page: usize) -> Result<Message> {
        let pages = self.items.len().div_ceil(PAGE).max(1);
        ensure!(page < pages, "invalid page");
        let entries = &self.items[page * PAGE..self.items.len().min((page + 1) * PAGE)];
        let up = self
            .directory
            .as_ref()
            .is_some_and(|p| cfg!(windows) || p.parent().is_some());
        Ok(Message::Text(
            json!({"type":"listing","listing":self.id,"path":self.directory,
            "up":up,"page":page,"pages":pages,"start":page*PAGE,"items":entries,
            "maxSize":downloads::MAX_FILE})
            .to_string()
            .into(),
        ))
    }

    fn item(&self, listing: u64, index: usize) -> Result<(PathBuf, &Item)> {
        ensure!(self.id == listing, "stale listing");
        let entry = self.items.get(index).context("unknown entry")?;
        let path = self
            .directory
            .as_deref()
            .unwrap_or(std::path::Path::new(""))
            .join(&entry.name);
        Ok((path, entry))
    }
}

#[derive(Default)]
struct Browser {
    listing: Option<Listing>,
    transfer: Option<Offer>,
}

impl Browser {
    async fn handle(&mut self, request: Request) -> Result<Message> {
        let current = || self.listing.as_ref().context("no listing");
        if let Request::Read { offer, offset } = request {
            let file = self.transfer.as_mut().context("no download")?;
            return file.read(offer, 0, offset).await;
        }
        self.transfer = None;
        let path = match request {
            Request::Home => Some(files::home().await?),
            Request::Roots => {
                if cfg!(windows) {
                    None
                } else {
                    Some(PathBuf::from("/"))
                }
            }
            Request::Up => current()?
                .directory
                .as_ref()
                .context("at root")?
                .parent()
                .map(PathBuf::from),
            Request::Refresh => current()?.directory.clone(),
            Request::Page { listing, page } => {
                ensure!(current()?.id == listing, "stale listing");
                return current()?.page(page);
            }
            Request::Open { listing, index } => {
                let (path, item) = current()?.item(listing, index)?;
                ensure!(item.folder, "not a folder");
                Some(path)
            }
            Request::Download { listing, index } => {
                let (path, item) = current()?.item(listing, index)?;
                ensure!(!item.folder, "not a file");
                let offer =
                    Offer::selected(path, item.size, item.modified.context("unknown timestamp")?)
                        .await?;
                let message = json!({"type":"download","offer":offer.id()});
                self.transfer = Some(offer);
                return Ok(Message::Text(message.to_string().into()));
            }
            Request::Cancel => return Ok(Message::Text(r#"{"type":"cancelled"}"#.into())),
            Request::Read { .. } => unreachable!(),
        };
        let listing = files::run(move || Listing::load(path)).await?;
        let message = listing.page(0)?;
        self.listing = Some(listing);
        Ok(message)
    }
}

async fn serve(mut socket: WebSocket, lease: &FileLease) -> Result<()> {
    let mut browser = Browser::default();
    while let Some(message) = timeout(Duration::from_secs(300), socket.recv()).await? {
        let command = match message? {
            Message::Text(data) if data.len() <= 1024 => serde_json::from_str(&data)?,
            Message::Ping(_) | Message::Pong(_) => continue,
            _ => break,
        };
        ensure!(lease.current(), "expired");
        let reply = match timeout(Duration::from_secs(15), browser.handle(command)).await? {
            Ok(message) => message,
            Err(_) => {
                browser.transfer = None;
                Message::Text(r#"{"type":"error"}"#.into())
            }
        };
        ensure!(lease.current(), "expired");
        timeout(Duration::from_secs(15), socket.send(reply)).await??;
    }
    Ok(())
}

pub(crate) async fn connection(socket: WebSocket, lease: FileLease) {
    tokio::select! {
        biased;
        _ = lease.expired() => {},
        _ = serve(socket, &lease) => {},
    }
}
