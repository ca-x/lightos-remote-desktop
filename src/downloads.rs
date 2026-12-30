//! File offers live only on the originating connection. The browser
//! selects by offer id and index. The server owns the path and validates sequential offsets.
use anyhow::{Context, Result, ensure};
use axum::extract::ws::Message;
use std::{
    path::PathBuf,
    time::{Duration, Instant, SystemTime},
};
use tokio::io::AsyncReadExt;

const CHUNK: usize = 256 * 1024;
pub(crate) const MAX_FILE: u64 = 128 * 1024 * 1024;
const TTL: Duration = Duration::from_secs(120);

#[cfg(target_os = "linux")]
pub fn uris(data: Option<Vec<u8>>) -> Vec<PathBuf> {
    let Some(bytes) = data else { return Vec::new() };
    String::from_utf8_lossy(&bytes)
        .lines()
        .filter_map(|line| {
            let url = reqwest::Url::parse(line).ok()?;
            if url.scheme() != "file"
                || url.host_str().is_some()
                || url.query().is_some()
                || url.fragment().is_some()
            {
                return None;
            }
            url.to_file_path().ok()
        })
        .take(33) // one extra signals overflow to the offer validator
        .collect()
}

struct Entry {
    name: String,
    file: tokio::fs::File,
    modified: SystemTime,
    size: u64,
    sent: u64,
}

pub(crate) fn valid_name(name: &str) -> bool {
    !name.contains(['/', '\\', ':'])
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
}

fn open(path: PathBuf) -> Result<Entry> {
    ensure!(crate::files::local(&path), "local path required");
    let meta = path.symlink_metadata()?;
    ensure!(
        !crate::files::link(&meta) && meta.is_file() && meta.len() <= MAX_FILE,
        "unsupported file"
    );
    #[cfg(unix)]
    ensure!(crate::files::local(&path.canonicalize()?), "virtual file");
    let name = path
        .file_name()
        .context("missing name")?
        .to_string_lossy()
        .into_owned();
    ensure!(valid_name(&name), "invalid filename");
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.custom_flags(0x00200000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = opts.open(path)?;
    let actual = file.metadata()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(
            actual.dev() == meta.dev() && actual.ino() == meta.ino(),
            "file replaced"
        );
    }
    ensure!(
        !crate::files::link(&actual) && actual.is_file() && actual.len() == meta.len(),
        "file changed"
    );
    Ok(Entry {
        name,
        file: tokio::fs::File::from_std(file),
        modified: actual.modified()?,
        size: actual.len(),
        sent: 0,
    })
}

pub struct Offer {
    id: u64,
    entries: Vec<Option<Entry>>,
    touched: Instant,
}
impl Offer {
    pub async fn create(paths: Vec<PathBuf>) -> Result<Self> {
        ensure!((1..=32).contains(&paths.len()), "unsupported file count");
        let entries = crate::files::run(move || {
            paths
                .into_iter()
                .map(open)
                .map(|r| r.map(Some))
                .collect::<Result<Vec<_>>>()
        })
        .await?;
        Ok(Self::new(entries))
    }
    pub(crate) async fn selected(path: PathBuf, size: u64, modified: SystemTime) -> Result<Self> {
        let entry = crate::files::run(move || {
            crate::files::check_directory(path.parent().context("missing folder")?)?;
            let entry = open(path)?;
            ensure!(
                entry.size == size && entry.modified == modified,
                "file changed"
            );
            Ok(entry)
        })
        .await?;
        Ok(Self::new(vec![Some(entry)]))
    }
    fn new(entries: Vec<Option<Entry>>) -> Self {
        Self {
            id: rand::random::<u64>() >> 12,
            entries,
            touched: Instant::now(),
        }
    }
    pub(crate) fn id(&self) -> u64 {
        self.id
    }
    pub fn expired(&self) -> bool {
        self.touched.elapsed() >= TTL
    }
    pub fn in_progress(&self) -> bool {
        !self.expired() && self.entries.iter().flatten().any(|file| file.sent > 0)
    }
    pub fn describe(&self) -> serde_json::Value {
        let files: Vec<_> = self
            .entries
            .iter()
            .flatten()
            .map(|e| serde_json::json!({"name":e.name,"size":e.size}))
            .collect();
        serde_json::json!({"type":"clipboard_files","offer":self.id,"files":files})
    }
    pub async fn read(&mut self, id: u64, index: u64, offset: u64) -> Result<Message> {
        ensure!(id == self.id && !self.expired(), "expired offer");
        let slot = self
            .entries
            .get_mut(usize::try_from(index)?)
            .context("unknown file")?;
        let entry = slot.as_mut().context("file already sent")?;
        ensure!(offset == entry.sent, "stale request");
        let len = (entry.size - entry.sent).min(CHUNK as u64) as usize;
        let mut data = Vec::with_capacity(17 + len);
        data.push(6);
        data.extend(id.to_le_bytes());
        data.extend((index as u32).to_le_bytes());
        data.extend((offset as u32).to_le_bytes());
        data.resize(17 + len, 0);
        entry.file.read_exact(&mut data[17..]).await?;
        let meta = entry.file.metadata().await?;
        ensure!(
            meta.len() == entry.size && meta.modified()? == entry.modified,
            "file changed"
        );
        entry.sent += len as u64;
        self.touched = Instant::now();
        if entry.sent == entry.size {
            *slot = None
        }
        Ok(Message::Binary(data.into()))
    }
    pub fn matches(&self, id: u64) -> bool {
        self.id == id
    }
}
