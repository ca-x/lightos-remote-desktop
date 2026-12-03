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
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)?;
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
    let versions = executable.parent()?.parent()?;
    if !versions.ends_with("remote-desktop/managed/versions") {
        return None;
    }
    // Electron's Windows log directory is a sibling of the runtime state directory.
    let user_data = versions.ancestors().nth(3)?;
    Some(user_data.join("logs").join("remote-desktop-runtime.log"))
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
