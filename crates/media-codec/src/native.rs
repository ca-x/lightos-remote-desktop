//! The GPU context, including COM/CUDA thread state, never leaves its owner.
//! One outstanding input is enough. Never let a stalled driver queue captures.
use super::*;
use anyhow::{bail, ensure};
#[cfg(windows)]
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::{sync::mpsc, time::Duration};
use tokio::sync::oneshot;
use worker_protocol::EncoderDevice;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod mf;
mod nv12;
use nv12::convert;

enum Pixels {
    Owned(Arc<[u8]>),
    #[cfg(target_os = "linux")]
    Dma(NativePixelBuffer),
    #[cfg(target_os = "linux")]
    Source(Arc<[u8]>, (u32, u32)),
    #[cfg(windows)]
    Shared(Arc<worker_protocol::windows_frame::Reader>),
    #[cfg(windows)]
    Texture(u8, Option<OwnedHandle>),
}
impl Pixels {
    fn bytes(&self) -> Option<&[u8]> {
        match self {
            Self::Owned(data) => Some(data),
            #[cfg(target_os = "linux")]
            Self::Dma(_) | Self::Source(..) => None,
            #[cfg(windows)]
            Self::Shared(frame) => Some(frame.pixels()),
            #[cfg(windows)]
            Self::Texture(..) => None,
        }
    }
}
struct Request {
    force_key: bool,
    rgba: Pixels,
    rate: EncoderRate,
    reply: oneshot::Sender<Result<EncodedFrame>>,
}
pub(crate) struct Native {
    #[cfg(target_os = "linux")]
    gpu_input: bool,
    force_key: bool,
    queue: mpsc::SyncSender<Request>,
    settings: EncoderSettings,
    rate: EncoderRate,
}
enum Surface<'a> {
    Bytes(&'a [u8]),
    #[cfg(target_os = "linux")]
    Dma(&'a NativePixelBuffer),
    #[cfg(target_os = "linux")]
    Source(&'a [u8], (u32, u32)),
    #[cfg(windows)]
    Texture(u8, Option<&'a OwnedHandle>),
}
type Driver = Box<dyn FnMut(Surface<'_>, u32, bool) -> Result<Vec<u8>>>;

pub(crate) fn open(
    backend: EncoderBackend,
    settings: EncoderSettings,
    hevc: bool,
    device: Option<EncoderDevice>,
) -> Result<Box<Native>> {
    let (tx, rx) = mpsc::sync_channel::<Request>(1);
    let EncoderSettings {
        width, height, fps, ..
    } = settings;
    ensure!(
        width % 2 == 0 && height % 2 == 0,
        "NV12 needs even dimensions"
    );
    let rate = EncoderRate {
        bitrate_bps: default_bitrate_for_fps(width, height, fps),
        fps,
    };
    std::thread::Builder::new()
        .name(format!("encode-{}", backend.id()))
        .spawn(move || {
            let mut driver: Option<Driver> = None;
            let mut nv12 = Vec::new();
            // Packed RGBA is ABGR in NVENC word order. Ask the encoder GPU
            // to subsample directly, preserving NV12 for older hardware.
            let mut packed = backend == EncoderBackend::Nvenc;
            while let Ok(req) = rx.recv() {
                let result = (|| {
                    let force_key = driver.is_none() || req.force_key;
                    let data = loop {
                        let first = driver.is_none();
                        let attempt = (|| {
                            if first {
                                #[cfg(target_os = "linux")]
                                use linux::open as create;
                                #[cfg(windows)]
                                use mf::open as create;
                                driver = Some(create(
                                    backend,
                                    settings,
                                    hevc,
                                    req.rate.bitrate_bps,
                                    device.clone(),
                                    packed,
                                )?);
                            }
                            #[cfg(windows)]
                            if let Pixels::Texture(index, handle) = &req.rgba {
                                ensure!(packed, "GPU texture import unavailable");
                                return driver.as_mut().unwrap()(
                                    Surface::Texture(*index, handle.as_ref()),
                                    req.rate.bitrate_bps,
                                    force_key,
                                );
                            }
                            #[cfg(target_os = "linux")]
                            if let Pixels::Dma(buffer) = &req.rgba {
                                return driver.as_mut().unwrap()(
                                    Surface::Dma(buffer),
                                    req.rate.bitrate_bps,
                                    force_key,
                                );
                            }
                            #[cfg(target_os = "linux")]
                            if let Pixels::Source(data, size) = &req.rgba {
                                return driver.as_mut().unwrap()(
                                    Surface::Source(data, *size),
                                    req.rate.bitrate_bps,
                                    force_key,
                                );
                            }
                            let rgba = req.rgba.bytes().context("missing CPU frame")?;
                            let pixels = if packed {
                                rgba
                            } else {
                                nv12.resize((width * height) as usize * 3 / 2, 0);
                                convert(rgba, &mut nv12, width as usize, height as usize);
                                &nv12
                            };
                            let pixels = Surface::Bytes(pixels);
                            driver.as_mut().unwrap()(pixels, req.rate.bitrate_bps, force_key)
                        })();
                        match attempt {
                            Err(_) if first && packed && req.rgba.bytes().is_some() => {
                                driver = None;
                                packed = false;
                            }
                            result => break result?,
                        }
                    };
                    ensure!(
                        data.len() <= 16 * 1024 * 1024 && !data.is_empty(),
                        "invalid hardware output"
                    );
                    let (key, codec) = if hevc {
                        (hevc_sync(&data), None)
                    } else {
                        h264_packet_info(&data)
                    };
                    ensure!(!force_key || key, "missing requested random access frame");
                    Ok(EncodedFrame { data, key, codec })
                })();
                let failed = result.is_err();
                #[cfg(target_os = "linux")]
                let failed = if failed && matches!(req.rgba, Pixels::Dma(_) | Pixels::Source(..)) {
                    // A rejected GPU import must not kill this worker before
                    // the caller can resubmit the same frame as CPU pixels.
                    driver = None;
                    false
                } else {
                    failed
                };
                if req.reply.send(result).is_err() || failed {
                    break;
                }
            }
        })?;
    Ok(Box::new(Native {
        #[cfg(target_os = "linux")]
        gpu_input: true,
        force_key: false,
        queue: tx,
        settings,
        rate,
    }))
}
impl VideoEncoder for Native {
    #[cfg(target_os = "linux")]
    fn accepts_native(&self) -> bool {
        self.gpu_input
    }
    #[cfg(target_os = "linux")]
    fn encode_native(&mut self, pixels: NativePixelBuffer) -> BoxFuture<'_, Result<EncodedFrame>> {
        self.encode_scaled(Pixels::Dma(pixels))
    }
    #[cfg(target_os = "linux")]
    fn encode_source(
        &mut self,
        rgba: Arc<[u8]>,
        size: (u32, u32),
    ) -> BoxFuture<'_, Result<EncodedFrame>> {
        self.encode_scaled(Pixels::Source(rgba, size))
    }
    fn request_keyframe(&mut self) -> bool {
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
    fn encode(&mut self, rgba: Arc<[u8]>) -> BoxFuture<'_, Result<EncodedFrame>> {
        Box::pin(self.encode_input(Pixels::Owned(rgba)))
    }
}

impl Native {
    #[cfg(target_os = "linux")]
    fn encode_scaled(&mut self, input: Pixels) -> BoxFuture<'_, Result<EncodedFrame>> {
        Box::pin(async move {
            let target = self.dimensions();
            let (source, retry) = match &input {
                Pixels::Dma(buf) => (buf.dimensions(), Pixels::Dma(buf.clone())),
                Pixels::Source(bytes, (w, h)) => {
                    ensure!(
                        *w <= 8192
                            && *h <= 8192
                            && u64::from(*w) * u64::from(*h) <= 33_554_432
                            && bytes.len() == *w as usize * *h as usize * 4,
                        "invalid GPU source"
                    );
                    ((*w, *h), Pixels::Source(bytes.clone(), (*w, *h)))
                }
                _ => bail!("missing GPU input"),
            };
            ensure!(
                source.0 >= target.0 && source.1 >= target.1,
                "GPU resize cannot upscale"
            );
            if self.gpu_input {
                if let Ok(frame) = self.encode_input(input).await {
                    return Ok(frame);
                }
                self.gpu_input = false;
                self.force_key = true;
            }
            let rgba = tokio::task::spawn_blocking(move || {
                let bytes = match retry {
                    Pixels::Dma(buf) => buf.rgba()?,
                    Pixels::Source(bytes, _) => bytes,
                    _ => unreachable!(),
                };
                RgbaScaler::default().resize(bytes, source, target)
            })
            .await??;
            self.encode(rgba).await
        })
    }

    async fn encode_input(&mut self, rgba: Pixels) -> Result<EncodedFrame> {
        if let Some(bytes) = rgba.bytes() {
            worker_protocol::validate_pixels(self.settings, bytes)?;
        }
        let (reply, result) = oneshot::channel();
        if self
            .queue
            .try_send(Request {
                force_key: std::mem::take(&mut self.force_key),
                rgba,
                rate: self.rate,
                reply,
            })
            .is_err()
        {
            bail!("encoder unavailable")
        }
        tokio::time::timeout(Duration::from_secs(5), result)
            .await
            .context("GPU frame timeout")?
            .context("driver exited")?
    }
}

#[cfg(windows)]
pub async fn worker_main(hevc: bool) -> Result<()> {
    use std::io::{Read, Write};
    use worker_protocol::{self as wire, Reply, RequestRef};
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let mut scratch = Vec::new();
    let mut encoder: Option<Box<Native>> = None;
    let mut shared = None;
    loop {
        let mut len = [0; 4];
        if input.read(&mut len[..1])? == 0 {
            return Ok(());
        }
        input.read_exact(&mut len[1..])?;
        let size = u32::from_be_bytes(len) as usize;
        ensure!(size <= wire::MAX_MESSAGE, "invalid message size");
        scratch.resize(size, 0);
        input.read_exact(&mut scratch)?;
        let reply = async {
            match wire::unpack::<RequestRef>(&scratch)? {
                RequestRef::Init { backend, settings } if encoder.is_none() => {
                    wire::validate_settings(settings)?;
                    encoder = Some(open(backend, settings, hevc, None)?);
                    Ok(Reply::Ready)
                }
                RequestRef::BindShared { handle } if shared.is_none() => {
                    let settings = encoder.as_ref().context("missing encoder")?.settings;
                    let len = settings.width as usize * settings.height as usize * 4;
                    shared = wire::windows_frame::Reader::open(handle, len)
                        .ok()
                        .map(Arc::new);
                    Ok(if shared.is_some() {
                        Reply::ReadySharedFrame
                    } else {
                        Reply::Ready
                    })
                }
                RequestRef::NextKeyframe => {
                    let encoder = encoder.as_mut().context("missing encoder")?;
                    ensure!(encoder.request_keyframe(), "keyframe request not supported");
                    Ok(Reply::Ready)
                }
                RequestRef::Texture {
                    index,
                    handle,
                    rate,
                } => {
                    let encoder = encoder.as_mut().context("missing encoder")?;
                    let texture = if let Some(handle) = handle {
                        ensure!(
                            handle > 0 && handle <= isize::MAX as u64,
                            "invalid texture handle"
                        );
                        // SAFETY: the parent transferred ownership of this duplicated
                        // handle. D3D keeps its own reference after the first import.
                        Some(unsafe { OwnedHandle::from_raw_handle(handle as usize as _) })
                    } else {
                        None
                    };
                    ensure!(
                        (index as usize) < crate::texture::SLOT_COUNT,
                        "invalid texture slot"
                    );
                    encoder.set_rate(rate)?;
                    let frame = encoder
                        .encode_input(Pixels::Texture(index, texture))
                        .await?;
                    Ok(Reply::Frame {
                        data: frame.data,
                        key: frame.key,
                        codec: frame.codec,
                    })
                }
                RequestRef::Frame { pixels, rate } => {
                    let encoder = encoder.as_mut().context("missing encoder")?;
                    encoder.set_rate(rate)?;
                    let rgba = if let Some(view) = &shared {
                        ensure!(pixels.is_empty(), "unexpected inline shared frame");
                        Pixels::Shared(view.clone())
                    } else {
                        worker_protocol::validate_pixels(encoder.settings, pixels)?;
                        Pixels::Owned(pixels.into())
                    };
                    let frame = encoder.encode_input(rgba).await?;
                    Ok(Reply::Frame {
                        data: frame.data,
                        key: frame.key,
                        codec: frame.codec,
                    })
                }
                _ => bail!("invalid encoder command"),
            }
        }
        .await
        .unwrap_or_else(|e: anyhow::Error| Reply::Error(format!("{e:#}")));
        let bytes = wire::pack(&reply)?;
        output.write_all(&(bytes.len() as u32).to_be_bytes())?;
        output.write_all(&bytes)?;
        output.flush()?;
    }
}
