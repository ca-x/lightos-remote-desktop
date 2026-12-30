//! Only the logged-in desktop user's access rights apply to remote files.
//! Keep all pathname operations on the impersonating thread. Only already
//! opened handles (with access granted by the OS) may cross an await.
use anyhow::{Result, ensure};
use std::path::{Path, PathBuf};

pub(crate) fn supported() -> bool {
    #[cfg(windows)]
    {
        crate::platform::windows::clipboard_supported()
    }
    #[cfg(unix)]
    {
        unsafe { libc::geteuid() != 0 }
    }
}

pub(crate) fn as_user<T>(operation: impl FnOnce() -> Result<T>) -> Result<T> {
    ensure!(supported(), "user desktop required");
    #[cfg(windows)]
    return crate::platform::windows::with_desktop_user(operation);
    #[cfg(unix)]
    operation()
}

pub(crate) async fn run<T: Send + 'static>(
    operation: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tokio::task::spawn_blocking(move || as_user(operation)).await?
}

pub(crate) async fn home() -> Result<PathBuf> {
    #[cfg(windows)]
    let path = tokio::task::spawn_blocking(crate::platform::windows::desktop_home).await??;
    #[cfg(unix)]
    let path = std::env::home_dir().ok_or_else(|| anyhow::anyhow!("home unavailable"))?;
    ensure!(path.is_absolute(), "invalid home");
    Ok(path)
}

#[cfg(windows)]
pub(crate) fn local_drive(letter: u8) -> bool {
    use windows::{Win32::Storage::FileSystem::GetDriveTypeW, core::PCWSTR};
    let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
    // Removable, fixed, optical or RAM disk. Never probe a network share.
    matches!(
        unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) },
        2 | 3 | 5 | 6
    )
}

pub(crate) fn local(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        matches!(path.components().next(), Some(Component::Prefix(p))
            if matches!(p.kind(), Prefix::Disk(letter) if local_drive(letter)))
    }
    #[cfg(unix)]
    {
        path.is_absolute()
            && !["/dev", "/proc", "/sys"]
                .iter()
                .any(|p| path.starts_with(p))
    }
}

pub(crate) fn link(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0 // reparse point, including junctions
    }
    #[cfg(unix)]
    meta.is_symlink()
}

// Paths come from directory entries, never from strings sent by the viewer.
// Re-check parents when opening an item in case a directory was replaced.
pub(crate) fn check_directory(path: &Path) -> Result<()> {
    ensure!(local(path), "local directory required");
    for part in path.ancestors() {
        let meta = part.symlink_metadata()?;
        ensure!(meta.is_dir() && !link(&meta), "unsafe directory");
    }
    Ok(())
}
