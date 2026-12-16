//! One authenticated, write-only batch per controller. The sender never
//! supplies a destination directory or an executable command.
use crate::cursor::UploadLease;
use anyhow::{Context, Result, bail, ensure};
use axum::extract::ws::{Message, WebSocket};
use serde::Deserialize;
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{fs, io::AsyncWriteExt, time::timeout};

const LIMIT: u64 = 64 * 1024 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    File { path: String, size: u64 },
    Folder { path: String },
    Finish,
}

fn relative(name: &str) -> Result<PathBuf> {
    ensure!(
        !name.is_empty() && name.len() <= 2048 && name.split('/').count() <= 48,
        "invalid path"
    );
    for part in name.split('/') {
        let stem = part
            .split('.')
            .next()
            .unwrap()
            .trim_end()
            .to_ascii_uppercase();
        ensure!(
            !part.is_empty()
                && part.len() <= 255
                && !part.ends_with([' ', '.'])
                && !part.contains(['\\', ':', '*', '?', '"', '<', '>', '|'])
                && !part.chars().any(char::is_control)
                && !matches!(
                    stem.as_str(),
                    "CON" | "NUL" | "PRN" | "AUX" | "CONIN$" | "CONOUT$"
                )
                && !["COM", "LPT"]
                    .iter()
                    .any(|p| stem.strip_prefix(p).is_some_and(
                        |s| s.chars().count() == 1 && s.contains(|c: char| c.is_numeric())
                    )),
            "invalid file name"
        );
    }
    Ok(PathBuf::from(name))
}

async fn directory(parent: &Path) -> Result<()> {
    if let Err(error) = fs::create_dir(parent).await
        && error.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(error.into());
    }
    let meta = fs::symlink_metadata(parent).await?;
    ensure!(meta.is_dir() && !meta.is_symlink(), "unsafe folder");
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(meta.file_attributes() & 0x400 == 0, "unsafe reparse point");
    }
    Ok(())
}

async fn save(ws: &mut WebSocket, lease: &UploadLease) -> Result<()> {
    let home = std::env::home_dir()
        .filter(|p| p.is_absolute())
        .context("home unavailable")?;
    let downloads = home.join("Downloads");
    directory(&downloads).await?;
    // A fresh private tree prevents collisions with previous drops. No existing
    // file can be replaced. Drop cleans the complete staging tree on failure.
    let staging = tempfile::Builder::new()
        .prefix(".lazycat-upload-")
        .tempdir_in(&downloads)?;
    let root = staging.path();
    let mut output: Option<fs::File> = None;
    let mut remaining = 0;
    let mut total = 0;
    let mut received = 0u64;
    let mut count = 0u32;
    let mut first = None;
    while let Some(msg) = timeout(Duration::from_secs(45), ws.recv()).await? {
        ensure!(lease.current(), "expired");
        match msg? {
            Message::Text(data) if remaining == 0 && data.len() <= 8192 => {
                let command: Command = serde_json::from_str(&data)?;
                let (path, size) = match command {
                    Command::Finish => {
                        ensure!(count > 0 && lease.current(), "invalid finish");
                        let target =
                            downloads.join(format!("Lazycat-{:016x}", rand::random::<u64>()));
                        // Commit has no await point between authorization and rename.
                        std::fs::rename(root, &target)?;
                        let _ = staging.keep();
                        let single = if count == 1 {
                            first.map(|p: PathBuf| target.join(p))
                        } else {
                            None
                        };
                        let opened =
                            lease.current() && reveal(lease, &target, single.as_deref()).is_ok();
                        let result = serde_json::json!({"done":true,"folder":target.file_name().unwrap().to_string_lossy(),"opened":opened});
                        ws.send(Message::Text(result.to_string().into())).await?;
                        return Ok(());
                    }
                    Command::File { path, size } => (relative(&path)?, Some(size)),
                    Command::Folder { path } => (relative(&path)?, None),
                };
                count += 1;
                ensure!(count <= 10000, "too many files");
                if count == 1 {
                    first = Some(path.clone());
                }
                let mut parent = root.to_path_buf();
                for name in path.parent().unwrap().iter() {
                    parent.push(name);
                    directory(&parent).await?;
                }
                ensure!(lease.current(), "expired");
                if let Some(size) = size {
                    ensure!(size <= LIMIT - total, "too large");
                    total += size;
                    remaining = size;
                    let file = fs::File::create_new(root.join(path)).await?;
                    if size > 0 {
                        output = Some(file);
                    }
                } else {
                    directory(&root.join(path)).await?;
                }
            }
            Message::Binary(data) if !data.is_empty() && data.len() as u64 <= remaining => {
                let file = output.as_mut().context("no file")?;
                file.write_all(&data).await?;
                remaining -= data.len() as u64;
                received += data.len() as u64;
                if remaining == 0 {
                    file.flush().await?;
                    output.take();
                }
            }
            Message::Ping(_) | Message::Pong(_) => continue,
            Message::Close(_) => return Ok(()),
            _ => bail!("invalid sequence"),
        }
        ensure!(lease.current(), "expired");
        ws.send(Message::Text(received.to_string().into())).await?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(crate) fn file_manager() -> tokio::process::Command {
    for program in [
        "xdg-open", "dolphin", "thunar", "nautilus", "nemo", "pcmanfm", "gio",
    ] {
        if let Some(executable) = platform_detect::find_executable(Path::new(program)) {
            let mut cmd = tokio::process::Command::new(executable);
            if program == "gio" {
                cmd.arg("open");
            }
            return cmd;
        }
    }
    tokio::process::Command::new("xdg-open")
}

fn reveal(_lease: &UploadLease, folder: &Path, _single: Option<&Path>) -> Result<()> {
    #[cfg(target_os = "linux")]
    let mut open = _lease.backend().file_manager();
    #[cfg(target_os = "macos")]
    let mut open = tokio::process::Command::new("/usr/bin/open");
    #[cfg(windows)]
    let mut open = tokio::process::Command::new("explorer.exe");
    #[cfg(target_os = "macos")]
    if let Some(path) = _single {
        open.arg("-R").arg(path);
    } else {
        open.arg(folder);
    }
    #[cfg(windows)]
    if let Some(path) = _single {
        open.arg("/select,").arg(path);
    } else {
        open.arg(folder);
    }
    #[cfg(target_os = "linux")]
    open.arg(folder);
    let mut child = open
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    tokio::spawn(async move {
        let _ = child.wait().await;
    });
    Ok(())
}

pub(crate) async fn connection(mut ws: WebSocket, lease: UploadLease) {
    let stop = lease.cancellation();
    let result = tokio::select! {
        biased;
        _=stop.cancelled()=>return,
        _=async {while lease.current(){tokio::time::sleep(Duration::from_millis(100)).await;}}=>return,
        result=save(&mut ws,&lease)=>result
    };
    if result.is_err() && lease.current() {
        let _ = ws.send(Message::Text(r#"{"error":true}"#.into())).await;
    }
    let _ = ws.send(Message::Close(None)).await;
}
