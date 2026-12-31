use crate::{
    CodecCapability, EncodedFrame, EncoderBackend, EncoderRate, EncoderSettings, VideoCodec,
    VideoEncoder, default_bitrate_for_fps,
    selection::valid_avc_codec,
    worker_protocol::{self as wire, Reply, RequestRef as Request},
};
use anyhow::{Context, Result, bail, ensure};
use bytes::Bytes;
use futures_util::{SinkExt, StreamExt, future::BoxFuture};
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tokio::{
    process::{Child, ChildStdin, ChildStdout, Command},
    time::timeout,
};
use tokio_util::codec::{FramedRead, FramedWrite, LengthDelimitedCodec};

#[derive(Clone, Copy, Debug)]
pub struct WorkerDeadlines {
    pub init: Duration,
    pub probe: Duration,
    pub encode: Duration,
}
impl Default for WorkerDeadlines {
    fn default() -> Self {
        Self {
            init: Duration::from_secs(5),
            probe: Duration::from_secs(10),
            encode: Duration::from_secs(3),
        }
    }
}
#[derive(Clone)]
pub struct HardwareEncoders {
    path: PathBuf,
    deadlines: WorkerDeadlines,
    devices: DeviceOverrides,
    native_worker: Option<bool>,
}
#[derive(Clone, Default)]
struct DeviceOverrides {
    vaapi: Option<OsString>,
    nvenc: Option<OsString>,
}
impl DeviceOverrides {
    fn from_environment() -> Self {
        Self {
            vaapi: std::env::var_os("LIGHTOS_VAAPI_DEVICE"),
            nvenc: std::env::var_os("LIGHTOS_NVENC_GPU"),
        }
    }
    fn device(&self, backend: EncoderBackend) -> Result<Option<wire::EncoderDevice>> {
        let device = match backend {
            EncoderBackend::Vaapi => self.vaapi.as_ref().map(|value| {
                let value = value
                    .to_str()
                    .context("LIGHTOS_VAAPI_DEVICE must be UTF-8")?;
                Ok(wire::EncoderDevice::Vaapi(PathBuf::from(value)))
            }),
            EncoderBackend::Nvenc => self.nvenc.as_ref().map(|value| {
                let value = value.to_str().context("LIGHTOS_NVENC_GPU must be UTF-8")?;
                ensure!(
                    !value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()),
                    "LIGHTOS_NVENC_GPU must be a nonnegative GPU index"
                );
                Ok(wire::EncoderDevice::Nvenc(
                    value.parse().context("invalid LIGHTOS_NVENC_GPU")?,
                ))
            }),
            _ => None,
        }
        .transpose()?;
        if let Some(device) = &device {
            device.validate()?;
        }
        Ok(device)
    }
}
impl HardwareEncoders {
    /// Packaged hosts use only the operating system drivers.
    pub fn discover() -> Self {
        Self::at(PathBuf::new())
    }

    pub async fn probe_format(&self, backend: EncoderBackend, hevc: bool) -> Result<String> {
        let settings = EncoderSettings {
            width: 640,
            height: 360,
            fps: 30,
            quality: 75,
        };
        let mut encoder = self.create_format(backend, settings, hevc)?;
        let frame = timeout(
            self.deadlines.probe,
            encoder.encode(vec![128; 640 * 360 * 4].into()),
        )
        .await??;
        ensure!(frame.key, "hardware encoder returned no sync frame");
        if hevc {
            return Ok("hvc1".into());
        }
        frame
            .codec
            .filter(|c| valid_avc_codec(c))
            .context("missing AVC profile")
    }

    pub fn at(path: PathBuf) -> Self {
        Self {
            path,
            deadlines: WorkerDeadlines::default(),
            devices: DeviceOverrides::from_environment(),
            native_worker: None,
        }
    }
    pub fn with_deadlines(mut self, deadlines: WorkerDeadlines) -> Self {
        self.deadlines = deadlines;
        self
    }
    fn check_path(&self) -> Result<()> {
        ensure!(
            self.path.is_absolute() && self.path.is_file(),
            "optional native codec worker is not installed"
        );
        Ok(())
    }
    pub async fn probe(&self) -> Vec<CodecCapability> {
        futures_util::future::join_all(EncoderBackend::HARDWARE.map(|backend| async move {
            let result = async {
                ensure!(
                    backend.supported_platform(),
                    "backend is unsupported on this operating system"
                );
                if self.path.as_os_str().is_empty() {
                    return self.probe_format(backend, false).await;
                }
                self.check_path()?;
                let request = match self.devices.device(backend)? {
                    Some(device) => Request::ProbeDevice { device },
                    None => Request::Probe { backend },
                };
                let mut worker = Worker::spawn(self, None)?;
                let result = worker.exchange(request, self.deadlines.probe).await;
                worker.stop().await;
                match result? {
                    Reply::Probe { codec } if valid_avc_codec(&codec) => Ok(codec),
                    _ => bail!("invalid native probe response"),
                }
            }
            .await;
            CodecCapability {
                codec: VideoCodec::H264,
                backend: backend.id(),
                hardware: true,
                available: result.is_ok(),
                codec_string: result.as_ref().ok().cloned(),
                reason: result
                    .as_ref()
                    .err()
                    .map(|e: &anyhow::Error| format!("{e:#}")),
                dynamic_quality: false,
                dynamic_bitrate: result.is_ok(),
                rate_update: "restart",
            }
        }))
        .await
    }
    pub(crate) fn identity(&self) -> Vec<(PathBuf, Option<String>)> {
        let mut paths = vec![self.path.clone()];
        #[cfg(target_os = "linux")]
        {
            paths.extend([
                PathBuf::from("/dev/nvidia0"),
                PathBuf::from("/proc/driver/nvidia/version"),
            ]);
            if let Ok(entries) = std::fs::read_dir("/dev") {
                paths.extend(
                    entries
                        .filter_map(Result::ok)
                        .filter(|entry| entry.file_name().to_string_lossy().starts_with("nvidia"))
                        .map(|entry| entry.path()),
                );
            }
            if let Ok(entries) = std::fs::read_dir("/dev/dri") {
                for entry in entries
                    .filter_map(Result::ok)
                    .filter(|entry| entry.file_name().to_string_lossy().starts_with("renderD"))
                {
                    paths.push(entry.path());
                    let device = PathBuf::from("/sys/class/drm")
                        .join(entry.file_name())
                        .join("device");
                    paths.extend([
                        device.clone(),
                        device.join("driver"),
                        device.join("driver/module/version"),
                    ]);
                }
            }
            if let Ok(Some(wire::EncoderDevice::Vaapi(path))) =
                self.devices.device(EncoderBackend::Vaapi)
            {
                paths.push(path);
            }
        }
        paths.sort();
        paths.dedup();
        let mut identity: Vec<_> = paths
            .into_iter()
            .map(|path| {
                let version = path == Path::new("/proc/driver/nvidia/version")
                    || (path.starts_with("/sys/class/drm")
                        && path.file_name().is_some_and(|name| name == "version"));
                let signature = file_signature(&path, version);
                (path, signature)
            })
            .collect();
        identity.extend([
            (
                PathBuf::from("env:LIGHTOS_VAAPI_DEVICE"),
                self.devices
                    .vaapi
                    .as_ref()
                    .map(|value| format!("{value:?}")),
            ),
            (
                PathBuf::from("env:LIGHTOS_NVENC_GPU"),
                self.devices
                    .nvenc
                    .as_ref()
                    .map(|value| format!("{value:?}")),
            ),
        ]);
        identity
    }
    pub fn create(
        &self,
        backend: EncoderBackend,
        settings: EncoderSettings,
    ) -> Result<Box<dyn VideoEncoder>> {
        if !self.path.as_os_str().is_empty() {
            return self.create_compat(backend, settings);
        }
        self.create_format(backend, settings, false)
    }
    pub fn create_format(
        &self,
        backend: EncoderBackend,
        settings: EncoderSettings,
        hevc: bool,
    ) -> Result<Box<dyn VideoEncoder>> {
        ensure!(
            backend.is_hardware() && backend.supported_platform(),
            "unavailable hardware backend"
        );
        wire::validate_settings(settings)?;
        #[cfg(target_os = "macos")]
        return Ok(Box::new(crate::videotoolbox::VideoToolbox::open(
            settings, hevc,
        )?));
        #[cfg(windows)]
        {
            // MFTs run third-party code. A driver crash must never take the host with it.
            let mut worker = Self::at(std::env::current_exe()?).with_deadlines(self.deadlines);
            worker.native_worker = Some(hevc);
            worker.deadlines.encode = Duration::from_secs(6);
            worker.create_compat(backend, settings)
        }
        #[cfg(target_os = "linux")]
        return Ok(crate::native::open(
            backend,
            settings,
            hevc,
            self.devices.device(backend)?,
        )?);
        #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
        bail!("no native encoder on this platform")
    }
    pub fn create_compat(
        &self,
        backend: EncoderBackend,
        settings: EncoderSettings,
    ) -> Result<Box<dyn VideoEncoder>> {
        ensure!(
            backend.is_hardware() && backend.supported_platform(),
            "invalid native hardware backend"
        );
        wire::validate_settings(settings)?;
        self.check_path()?;
        let device = self.devices.device(backend)?;
        Ok(Box::new(HardwareEncoder {
            factory: self.clone(),
            backend,
            settings,
            device,
            rate: EncoderRate {
                bitrate_bps: default_bitrate_for_fps(settings.width, settings.height, settings.fps),
                fps: settings.fps,
            },
            worker: None,
            last_restart: None,
            #[cfg(windows)]
            texture_rejected: false,
            #[cfg(windows)]
            force_key: false,
        }))
    }
}

fn file_signature(path: &Path, read_contents: bool) -> Option<String> {
    std::fs::metadata(path).ok().map(|metadata| {
        let mut signature = {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                format!(
                    "{}:{}:{}:{}:uid={}:gid={}:ctime={}:{}:{}:{:?}",
                    metadata.dev(),
                    metadata.ino(),
                    metadata.rdev(),
                    metadata.mode(),
                    metadata.uid(),
                    metadata.gid(),
                    metadata.ctime(),
                    metadata.ctime_nsec(),
                    metadata.len(),
                    metadata.modified().ok()
                )
            }
            #[cfg(not(unix))]
            {
                format!("{}:{:?}", metadata.len(), metadata.modified().ok())
            }
        };
        if read_contents {
            use std::io::Read;
            let contents = std::fs::File::open(path)
                .and_then(|file| {
                    let mut contents = String::new();
                    file.take(4096).read_to_string(&mut contents)?;
                    Ok(contents)
                })
                .ok();
            signature.push_str(&format!(":{contents:?}"));
        }
        signature
    })
}

struct Worker {
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    shared: Option<wire::shared_frame::SharedFrame>,
    #[cfg(windows)]
    shared: Option<wire::windows_frame::Writer>,
    #[cfg(windows)]
    offer_shared: bool,
    // Each new child starts with an empty set, including after a driver restart.
    #[cfg(windows)]
    textures: [Option<u64>; crate::texture::SLOT_COUNT],
    child: Child,
    input: FramedWrite<ChildStdin, LengthDelimitedCodec>,
    output: FramedRead<ChildStdout, LengthDelimitedCodec>,
    poisoned: bool,
    produced: bool,
}
impl Worker {
    fn spawn(factory: &HardwareEncoders, frame_size: Option<usize>) -> Result<Self> {
        let mut command = Command::new(&factory.path);
        if let Some(hevc) = factory.native_worker {
            // The private worker serializes commands and already owns a
            // separate GPU thread. It doesn't need a runtime thread per CPU.
            command.env("TOKIO_WORKER_THREADS", "1");
            command.arg(if hevc {
                "--internal-hevc-worker"
            } else {
                "--internal-avc-worker"
            });
        }
        // The codec worker is a console-subsystem binary; without a console of
        // its own Windows would pop a terminal window on the user desktop.
        #[cfg(windows)]
        command.creation_flags(0x08000000);
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        let shared = {
            use wire::shared_frame::{CHILD_FD, ENV, NEGOTIATE_ENV, SharedFrame};
            let shared = frame_size.and_then(|length| SharedFrame::new(length).ok());
            command.env_remove(ENV);
            command.env_remove(NEGOTIATE_ENV);
            if let Some(frame) = &shared {
                let fd = frame.fd();
                command.env(ENV, CHILD_FD.to_string());
                command.env(NEGOTIATE_ENV, "1");
                // SAFETY: only async-signal-safe descriptor operations run
                // between fork and exec. The parent keeps the original file.
                unsafe {
                    command.pre_exec(move || {
                        if (fd != CHILD_FD && libc::dup2(fd, CHILD_FD) < 0)
                            || libc::fcntl(CHILD_FD, libc::F_SETFD, 0) < 0
                        {
                            return Err(std::io::Error::last_os_error());
                        }
                        Ok(())
                    });
                }
            }
            shared
        };
        #[cfg(not(any(target_os = "linux", target_os = "macos")))]
        let _ = frame_size;
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(if factory.native_worker.is_some() {
                Stdio::inherit()
            } else {
                Stdio::null()
            })
            .kill_on_drop(true)
            .spawn()
            .context("start native codec worker")?;
        let input = FramedWrite::new(
            child.stdin.take().context("missing native stdin")?,
            LengthDelimitedCodec::builder()
                .max_frame_length(wire::MAX_MESSAGE)
                .new_codec(),
        );
        let output = FramedRead::new(
            child.stdout.take().context("missing native stdout")?,
            LengthDelimitedCodec::builder()
                .max_frame_length(wire::MAX_MESSAGE)
                .new_codec(),
        );
        Ok(Self {
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            shared,
            #[cfg(windows)]
            shared: None,
            #[cfg(windows)]
            offer_shared: factory.native_worker.is_some(),
            #[cfg(windows)]
            textures: [None; crate::texture::SLOT_COUNT],
            child,
            input,
            output,
            poisoned: false,
            produced: false,
        })
    }
    async fn stop(&mut self) {
        let _ = self.child.start_kill();
        let _ = timeout(Duration::from_secs(1), self.child.wait()).await;
    }
    async fn exchange(&mut self, request: Request<'_>, deadline: Duration) -> Result<Reply> {
        if self.poisoned {
            self.stop().await;
            bail!("codec worker previous request was interrupted");
        }
        self.poisoned = true;
        let result = timeout(deadline, async {
            #[cfg(any(windows, target_os = "linux", target_os = "macos"))]
            let request = match request {
                Request::Frame { pixels, rate } if self.shared.is_some() => {
                    self.shared.as_mut().unwrap().write(pixels)?;
                    Request::Frame { pixels: &[], rate }
                }
                request => request,
            };
            self.input
                .send(Bytes::from(wire::pack(&request)?))
                .await
                .context("write native codec request")?;
            let bytes = self.output.next().await.ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "native codec worker exited",
                )
            })??;
            let reply = wire::unpack(&bytes)?;
            if let Reply::Error(reason) = reply {
                bail!("native codec: {reason}");
            }
            Ok(reply)
        })
        .await
        .context("native codec worker timed out")
        .and_then(std::convert::identity);
        if result.is_err() {
            self.stop().await;
        } else {
            self.poisoned = false;
        }
        result
    }
}
struct HardwareEncoder {
    factory: HardwareEncoders,
    backend: EncoderBackend,
    settings: EncoderSettings,
    device: Option<wire::EncoderDevice>,
    rate: EncoderRate,
    worker: Option<Worker>,
    last_restart: Option<std::time::Instant>,
    #[cfg(windows)]
    texture_rejected: bool,
    #[cfg(windows)]
    force_key: bool,
}
impl VideoEncoder for HardwareEncoder {
    #[cfg(windows)]
    fn request_keyframe(&mut self) -> bool {
        if self.factory.native_worker.is_none() || self.backend != EncoderBackend::Nvenc {
            return false;
        }
        // Coalesce PLIs until the next actual encode. Keep the worker and
        // the registered Direct3D texture alive across a static interval.
        self.force_key = true;
        true
    }
    fn dimensions(&self) -> (u32, u32) {
        (self.settings.width, self.settings.height)
    }
    fn set_rate(&mut self, rate: EncoderRate) -> Result<()> {
        rate.validate()?;
        self.rate = rate;
        Ok(())
    }
    fn encode(&mut self, pixels: Arc<[u8]>) -> BoxFuture<'_, Result<EncodedFrame>> {
        Box::pin(async move {
            wire::validate_pixels(self.settings, &pixels)?;
            self.ensure_worker().await?;
            let result = self.submit_pixels(&pixels).await;
            if let Err(error) = &result
                && self.restart_lost_worker(error)
            {
                self.ensure_worker().await?;
                return self.submit_pixels(&pixels).await;
            }
            result
        })
    }
    #[cfg(windows)]
    fn accepts_native(&self) -> bool {
        self.factory.native_worker.is_some()
            && self.backend == EncoderBackend::Nvenc
            && !self.texture_rejected
    }
    #[cfg(windows)]
    fn encode_native(
        &mut self,
        pixels: crate::NativePixelBuffer,
    ) -> BoxFuture<'_, Result<EncodedFrame>> {
        Box::pin(async move {
            ensure!(
                self.accepts_native(),
                "native texture transport unavailable"
            );
            self.ensure_worker().await?;
            let result = self.submit_texture(&pixels).await;
            if let Err(error) = &result
                && self.restart_lost_worker(error)
            {
                // A terminated child can leave the shared surface locked.
                // Skip this unsubmitted frame. The scheduler requests the
                // latest capture and a new worker starts with an IDR.
                pixels.retire();
                return Ok(EncodedFrame {
                    data: Vec::new(),
                    key: false,
                    codec: None,
                });
            }
            if let Ok(encoded) = result {
                return Ok(encoded);
            }
            // Hybrid laptops may capture on an adapter different from NVENC.
            // Open a new worker for this same frame, then stay on the existing
            // shared RGBA path. The new worker starts with an IDR.
            self.texture_rejected = true;
            if let Some(mut worker) = self.worker.take() {
                worker.stop().await
            }
            // Import or GPU scaling may fail on the first resized frame.
            // Retry the same pixels at the negotiated size, off the I/O task.
            let size = self.dimensions();
            let rgba = tokio::task::spawn_blocking(move || {
                crate::RgbaScaler::default().resize(pixels.rgba()?, pixels.dimensions(), size)
            })
            .await??;
            self.encode(rgba).await
        })
    }
}
impl HardwareEncoder {
    // A disappearing process is different from an unsupported texture or
    // a codec error. Only retry a proven native path, once per incident.
    // Never replay a frame after it has been returned to the sender.
    fn restart_lost_worker(&mut self, error: &anyhow::Error) -> bool {
        use std::io::ErrorKind;
        let Some(worker) = self.worker.as_mut() else {
            return false;
        };
        if self.factory.native_worker.is_none()
            || !worker.produced
            || self
                .last_restart
                .is_some_and(|when| when.elapsed() < Duration::from_secs(10))
        {
            return false;
        }
        // exchange stops a poisoned worker on *any* error. In that case
        // only a broken pipe/EOF is evidence of unexpected worker exit.
        let exited = if worker.poisoned {
            error.downcast_ref::<std::io::Error>().is_some_and(|e| {
                matches!(
                    e.kind(),
                    ErrorKind::UnexpectedEof
                        | ErrorKind::BrokenPipe
                        | ErrorKind::ConnectionReset
                        | ErrorKind::NotConnected
                )
            })
        } else {
            // Handle duplication can fail before the IPC exchange begins.
            worker.child.try_wait().is_ok_and(|status| status.is_some())
        };
        if exited {
            self.worker = None;
            self.last_restart = Some(std::time::Instant::now());
        }
        exited
    }

    async fn submit_pixels(&mut self, pixels: &[u8]) -> Result<EncodedFrame> {
        // Most Windows GPU sessions never submit CPU pixels. Defer the
        // pagefile section until the first RGBA frame, even if it comes
        // after many texture frames. A failed offer keeps the inline path.
        #[cfg(windows)]
        if let Some(worker) = self.worker.as_mut()
            && std::mem::take(&mut worker.offer_shared)
            && let Ok((view, handle)) =
                wire::windows_frame::Writer::new(&worker.child, pixels.len())
        {
            match worker
                .exchange(Request::BindShared { handle }, self.factory.deadlines.init)
                .await?
            {
                Reply::ReadySharedFrame => worker.shared = Some(view),
                Reply::Ready => {}
                _ => bail!("invalid shared-frame reply"),
            }
        }
        self.submit(Request::Frame {
            pixels,
            rate: self.rate,
        })
        .await
    }
    #[cfg(windows)]
    async fn submit_texture(&mut self, pixels: &crate::NativePixelBuffer) -> Result<EncodedFrame> {
        let worker = self.worker.as_ref().context("missing texture worker")?;
        let index = pixels.index as usize;
        let handle = if worker.textures[index] == Some(pixels.allocation) {
            None
        } else {
            Some(pixels.duplicate(&worker.child)?)
        };
        let frame = self
            .submit(Request::Texture {
                index: pixels.index,
                handle,
                rate: self.rate,
            })
            .await?;
        // Only acknowledge the import after the child has encoded this frame.
        if let Some(worker) = self.worker.as_mut() {
            worker.textures[index] = Some(pixels.allocation);
        }
        Ok(frame)
    }

    async fn ensure_worker(&mut self) -> Result<()> {
        #[cfg(windows)]
        if std::mem::take(&mut self.force_key)
            && let Some(worker) = self.worker.as_mut()
            && !matches!(
                worker
                    .exchange(Request::NextKeyframe, self.factory.deadlines.encode)
                    .await,
                Ok(Reply::Ready)
            )
        {
            // A fresh worker always starts with an independent frame.
            worker.stop().await;
            self.worker = None;
        }
        if self.worker.is_none() {
            let frame_size = self.settings.width as usize * self.settings.height as usize * 4;
            let mut worker = Worker::spawn(&self.factory, Some(frame_size))?;
            let request = match &self.device {
                Some(device) => Request::InitDevice {
                    device: device.clone(),
                    settings: self.settings,
                },
                None => Request::Init {
                    backend: self.backend,
                    settings: self.settings,
                },
            };
            let reply = worker
                .exchange(request, self.factory.deadlines.init)
                .await?;
            ensure!(
                matches!(reply, Reply::Ready | Reply::ReadySharedFrame),
                "invalid codec initialization response"
            );
            #[cfg(any(target_os = "linux", target_os = "macos"))]
            if matches!(reply, Reply::ReadySharedFrame) {
                ensure!(
                    worker.shared.is_some(),
                    "worker acknowledged an unavailable shared frame"
                );
            } else {
                // Older workers ignore the inherited descriptor. Continue
                // sending complete pixels over the compatible v1 protocol.
                worker.shared = None;
            }
            #[cfg(not(any(target_os = "linux", target_os = "macos")))]
            ensure!(
                matches!(reply, Reply::Ready),
                "unexpected shared-frame acknowledgement"
            );
            self.worker = Some(worker);
        }
        Ok(())
    }
    async fn submit(&mut self, request: Request<'_>) -> Result<EncodedFrame> {
        let worker = self.worker.as_mut().context("missing native worker")?;
        match worker
            .exchange(request, self.factory.deadlines.encode)
            .await?
        {
            Reply::Frame { data, key, codec } => {
                ensure!(
                    codec.as_deref().is_none_or(valid_avc_codec),
                    "invalid native codec profile"
                );
                worker.produced |= !data.is_empty();
                Ok(EncodedFrame { data, key, codec })
            }
            _ => {
                worker.stop().await;
                bail!("invalid native encode response");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    fn gpu_overrides_are_explicit_and_backend_specific() {
        use wire::EncoderDevice;

        let overrides = DeviceOverrides {
            vaapi: Some("/dev/dri/by-path/pci-0000:03:00.0-render".into()),
            nvenc: Some("1".into()),
        };
        assert_eq!(
            overrides.device(EncoderBackend::Vaapi).unwrap(),
            Some(EncoderDevice::Vaapi(PathBuf::from(
                "/dev/dri/by-path/pci-0000:03:00.0-render"
            )))
        );
        assert_eq!(
            overrides.device(EncoderBackend::Nvenc).unwrap(),
            Some(EncoderDevice::Nvenc(1))
        );
        assert_eq!(overrides.device(EncoderBackend::Amf).unwrap(), None);
        assert_eq!(
            DeviceOverrides::default()
                .device(EncoderBackend::Vaapi)
                .unwrap(),
            None
        );
    }

    #[test]
    fn gpu_overrides_reject_invalid_values_without_changing_other_backends() {
        for value in [
            "",
            "-1",
            "+1",
            " 1",
            "1.0",
            "all",
            "2147483648",
            "4294967296",
        ] {
            let overrides = DeviceOverrides {
                nvenc: Some(value.into()),
                ..Default::default()
            };
            assert!(
                overrides.device(EncoderBackend::Nvenc).is_err(),
                "{value:?}"
            );
            assert!(overrides.device(EncoderBackend::Vaapi).unwrap().is_none());
        }
        for value in ["", "renderD128", "/dev/dri/renderD128\0"] {
            let overrides = DeviceOverrides {
                vaapi: Some(value.into()),
                ..Default::default()
            };
            assert!(
                overrides.device(EncoderBackend::Vaapi).is_err(),
                "{value:?}"
            );
            assert!(overrides.device(EncoderBackend::Nvenc).unwrap().is_none());
        }
    }

    #[test]
    fn gpu_override_changes_invalidate_the_capability_identity() {
        let mut factory = HardwareEncoders::at(PathBuf::from("/missing/codec-worker"));
        factory.devices = DeviceOverrides::default();
        let automatic = factory.identity();
        factory.devices.nvenc = Some("1".into());
        let selected = factory.identity();
        assert_ne!(automatic, selected);
        factory.devices.nvenc = Some("2".into());
        assert_ne!(selected, factory.identity());
    }

    #[test]
    fn gpu_driver_signature_covers_contents_even_with_unchanged_size_and_mtime() {
        use std::{
            fs::{File, FileTimes},
            time::{SystemTime, UNIX_EPOCH},
        };
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("version");
        let modified: SystemTime = UNIX_EPOCH + Duration::from_secs(1_000_000);
        let write = |contents| {
            std::fs::write(&path, contents).unwrap();
            File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_times(FileTimes::new().set_modified(modified))
                .unwrap();
        };
        write("driver-1");
        let before = file_signature(&path, true).unwrap();
        assert!(before.contains("driver-1"));
        write("driver-2");
        let after = file_signature(&path, true).unwrap();
        assert!(after.contains("driver-2"));
        assert_ne!(before, after);
    }

    #[cfg(unix)]
    #[test]
    fn gpu_device_signature_includes_ownership_and_change_time() {
        use std::os::unix::fs::MetadataExt;
        let file = tempfile::NamedTempFile::new().unwrap();
        let metadata = file.as_file().metadata().unwrap();
        let signature = file_signature(file.path(), false).unwrap();
        assert!(signature.contains(&format!(
            "uid={}:gid={}:ctime={}:{}:",
            metadata.uid(),
            metadata.gid(),
            metadata.ctime(),
            metadata.ctime_nsec()
        )));
    }

    #[cfg(unix)]
    #[test]
    fn gpu_overrides_reject_non_utf8_values() {
        use std::os::unix::ffi::OsStringExt;
        let invalid = OsString::from_vec(vec![0xff]);
        let overrides = DeviceOverrides {
            vaapi: Some(invalid.clone()),
            nvenc: Some(invalid),
        };
        assert!(overrides.device(EncoderBackend::Vaapi).is_err());
        assert!(overrides.device(EncoderBackend::Nvenc).is_err());
    }
}
