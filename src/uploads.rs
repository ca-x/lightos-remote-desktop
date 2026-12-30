//! One authenticated, write-only batch per controller. The sender never
//! supplies a destination directory or an executable command.
use crate::{cursor::FileLease, files};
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

fn directory(parent: &Path) -> Result<()> {
    if let Err(error) = std::fs::create_dir(parent)
        && error.kind() != std::io::ErrorKind::AlreadyExists
    {
        return Err(error.into());
    }
    let meta = parent.symlink_metadata()?;
    ensure!(meta.is_dir() && !files::link(&meta), "unsafe folder");
    Ok(())
}

// Never let TempDir's destructor run outside the desktop user's scope on
// the Windows service, including when the transfer future is cancelled.
struct Staging(PathBuf);
impl Drop for Staging {
    fn drop(&mut self) {
        let _ = files::as_user(|| Ok(std::fs::remove_dir_all(&self.0)?));
    }
}

// A preflight existence check followed by std::fs::rename can overwrite a
// concurrent download. Commit each top-level item with the OS's no-replace move.
#[cfg(unix)]
fn move_new(from: &Path, to: &Path) -> Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    #[cfg(target_os = "linux")]
    let result = unsafe {
        libc::renameat2(
            libc::AT_FDCWD,
            from.as_ptr(),
            libc::AT_FDCWD,
            to.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    #[cfg(target_os = "macos")]
    let result = unsafe { libc::renamex_np(from.as_ptr(), to.as_ptr(), libc::RENAME_EXCL) };
    if result != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    Ok(())
}

#[cfg(windows)]
fn move_new(from: &Path, to: &Path) -> Result<()> {
    use windows::{Win32::Storage::FileSystem::MoveFileW, core::HSTRING};
    unsafe {
        MoveFileW(
            &HSTRING::from(from.as_os_str()),
            &HSTRING::from(to.as_os_str()),
        )?;
    }
    Ok(())
}

fn publish_item(source: &Path, downloads: &Path, lease: &FileLease) -> Result<PathBuf> {
    let original = source.file_name().context("missing name")?;
    let meta = source.symlink_metadata()?;
    ensure!(
        !files::link(&meta) && (meta.is_file() || meta.is_dir()),
        "unsafe item"
    );
    let (stem, extension) = if meta.is_dir() {
        (original, None)
    } else {
        (
            source.file_stem().context("missing name")?,
            source.extension(),
        )
    };
    let mut name = original.to_os_string();
    for n in 1..=10000 {
        let target = downloads.join(&name);
        ensure!(lease.current(), "expired");
        match move_new(source, &target) {
            Ok(()) => return Ok(target),
            Err(error) if target.symlink_metadata().is_err() => return Err(error),
            Err(_) => {
                name = stem.to_os_string();
                name.push(format!(" ({n})"));
                if let Some(ext) = extension {
                    name.push(".");
                    name.push(ext);
                }
            }
        }
    }
    bail!("too many conflicting names")
}

fn publish(root: &Path, downloads: &Path, lease: &FileLease) -> Result<Option<PathBuf>> {
    files::check_directory(root)?;
    let sources = root
        .read_dir()?
        .map(|e| e.map(|child| child.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    ensure!(!sources.is_empty(), "empty batch");
    let mut moved = Vec::new();
    for source in &sources {
        match publish_item(source, downloads, lease) {
            Ok(target) => moved.push(target),
            Err(error) => {
                for (target, source) in moved.iter().zip(&sources).rev() {
                    let _ = move_new(target, source);
                }
                return Err(error);
            }
        }
    }
    Ok(if moved.len() == 1 { moved.pop() } else { None })
}

async fn save(ws: &mut WebSocket, lease: &FileLease) -> Result<()> {
    let home = files::home().await?;
    let downloads = home.join("Downloads");
    let staging = files::run(move || {
        files::check_directory(&home)?;
        directory(&downloads)?;
        let dir = tempfile::Builder::new()
            .prefix(".lazycat-upload-")
            .tempdir_in(&downloads)?;
        Ok(Staging(dir.keep()))
    })
    .await?;
    let root = &staging.0;
    let mut output: Option<fs::File> = None;
    let mut remaining = 0;
    let mut total = 0;
    let mut received = 0u64;
    let mut count = 0u32;
    while let Some(msg) = timeout(Duration::from_secs(45), ws.recv()).await? {
        ensure!(lease.current(), "expired");
        match msg? {
            Message::Text(data) if remaining == 0 && data.len() <= 8192 => {
                let command: Command = serde_json::from_str(&data)?;
                let (path, size) = match command {
                    Command::Finish => {
                        ensure!(count > 0 && lease.current(), "invalid finish");
                        let downloads = root.parent().context("missing downloads directory")?;
                        let single = files::as_user(|| publish(root, downloads, lease))?;
                        let opened =
                            lease.current() && reveal(lease, downloads, single.as_deref()).is_ok();
                        let name = single
                            .as_deref()
                            .and_then(Path::file_name)
                            .and_then(|n| n.to_str());
                        let result = serde_json::json!({"done":true,"folder":"","name":name,"opened":opened});
                        ws.send(Message::Text(result.to_string().into())).await?;
                        return Ok(());
                    }
                    Command::File { path, size } => (relative(&path)?, Some(size)),
                    Command::Folder { path } => (relative(&path)?, None),
                };
                count += 1;
                ensure!(count <= 10000, "too many files");
                if let Some(size) = size {
                    ensure!(size <= LIMIT - total, "too large");
                    total += size;
                    remaining = size;
                }
                let mut parent = root.to_owned();
                let file = files::run(move || {
                    files::check_directory(&parent)?;
                    for name in path.parent().unwrap().iter() {
                        parent.push(name);
                        directory(&parent)?;
                    }
                    parent.push(path.file_name().context("missing name")?);
                    if size.is_some() {
                        let file = std::fs::File::create_new(parent)?;
                        Ok((size != Some(0)).then_some(file))
                    } else {
                        directory(&parent)?;
                        Ok(None)
                    }
                })
                .await?;
                output = file.map(fs::File::from_std);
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

fn reveal(_lease: &FileLease, folder: &Path, _single: Option<&Path>) -> Result<()> {
    #[cfg(target_os = "linux")]
    let mut open = _lease.backend().file_manager();
    #[cfg(target_os = "macos")]
    let mut open = tokio::process::Command::new("/usr/bin/open");
    #[cfg(windows)]
    let mut open = {
        if crate::platform::windows::consent_host_enabled() {
            #[cfg(feature = "windows-consent")]
            return crate::platform::windows::reveal_upload(folder, _single);
            #[cfg(not(feature = "windows-consent"))]
            bail!("no interactive shell");
        }
        tokio::process::Command::new("explorer.exe")
    };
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

pub(crate) async fn connection(mut ws: WebSocket, lease: FileLease) {
    let result = tokio::select! {
        biased;
        _ = lease.expired() => return,
        result=save(&mut ws,&lease)=>result
    };
    if result.is_err() && lease.current() {
        let _ = ws.send(Message::Text(r#"{"error":true}"#.into())).await;
    }
    let _ = ws.send(Message::Close(None)).await;
}
