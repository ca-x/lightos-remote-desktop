use std::{
    fs::{File, OpenOptions},
    io::{self, Seek, Write},
    path::{Path, PathBuf},
};

const MAX_LOG_BYTES: u64 = 512 * 1024;

pub(super) struct ClientLog {
    file: File,
    len: u64,
}

impl ClientLog {
    pub(super) fn open() -> io::Result<Option<Self>> {
        let Some(path) = client_log_path(&std::env::current_exe()?) else {
            return Ok(None);
        };
        let mut options = OpenOptions::new();
        options.write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(path)?;
        let len = file.seek(io::SeekFrom::End(0))?;
        let mut log = Self { file, len };
        writeln!(
            log,
            "lightos-remoted {} started (pid={})",
            env!("CARGO_PKG_VERSION"),
            std::process::id()
        )?;
        Ok(Some(log))
    }
}

fn client_log_path(executable: &Path) -> Option<PathBuf> {
    // macOS bundles nest the executable below the installed version directory.
    let versions = executable
        .ancestors()
        .find(|path| path.ends_with("remote-desktop/managed/versions"))?;
    let user_data = versions.ancestors().nth(3)?;
    #[cfg(target_os = "macos")]
    let logs = {
        let profiles = user_data.parent()?;
        if !profiles.ends_with("Library/Application Support") {
            return None;
        }
        profiles.parent()?.join("Logs").join(user_data.file_name()?)
    };
    #[cfg(not(target_os = "macos"))]
    let logs = user_data.join("logs");
    Some(logs.join("remote-desktop-runtime.log"))
}

impl Write for ClientLog {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let bytes = buf.len() as u64;
        if bytes > MAX_LOG_BYTES {
            return Ok(buf.len());
        }
        if self.len > MAX_LOG_BYTES - bytes {
            self.file.set_len(0)?;
            self.file.rewind()?;
            self.len = 0;
        }
        let written = self.file.write(buf)?;
        self.len += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}
