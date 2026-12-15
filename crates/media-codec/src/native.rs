//! The GPU context, including COM/CUDA thread state, never leaves its owner.
//! One outstanding input is enough. Never let a stalled driver queue captures.
use super::*;
use anyhow::{bail, ensure};
use std::{sync::mpsc, time::Duration};
use tokio::sync::oneshot;
use worker_protocol::EncoderDevice;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(windows)]
mod mf;

struct Request {
    rgba: Arc<[u8]>,
    rate: EncoderRate,
    reply: oneshot::Sender<Result<EncodedFrame>>,
}
struct Native {
    queue: mpsc::SyncSender<Request>,
    settings: EncoderSettings,
    rate: EncoderRate,
}
type Driver = Box<dyn FnMut(&[u8], u32, bool) -> Result<Vec<u8>>>;

pub fn open(
    backend: EncoderBackend,
    settings: EncoderSettings,
    hevc: bool,
    device: Option<EncoderDevice>,
) -> Result<Box<dyn VideoEncoder>> {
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
            let mut driver = None;
            let mut nv12 = vec![0; (width * height) as usize * 3 / 2];
            while let Ok(req) = rx.recv() {
                let result = (|| {
                    let first = driver.is_none();
                    if first {
                        #[cfg(windows)]
                        let native = mf::open(
                            backend,
                            settings,
                            hevc,
                            req.rate.bitrate_bps,
                            device.clone(),
                        )?;
                        #[cfg(target_os = "linux")]
                        let native = linux::open(
                            backend,
                            settings,
                            hevc,
                            req.rate.bitrate_bps,
                            device.clone(),
                        )?;
                        driver = Some(native);
                    }
                    convert(&req.rgba, &mut nv12, width as usize, height as usize);
                    let data = driver.as_mut().unwrap()(&nv12, req.rate.bitrate_bps, first)?;
                    ensure!(
                        data.len() <= 16 * 1024 * 1024 && !data.is_empty(),
                        "invalid hardware output"
                    );
                    let (key, codec) = if hevc {
                        (hevc_sync(&data), None)
                    } else {
                        h264_packet_info(&data)
                    };
                    ensure!(!first || key, "missing initial random access frame");
                    Ok(EncodedFrame { data, key, codec })
                })();
                let failed = result.is_err();
                if req.reply.send(result).is_err() || failed {
                    break;
                }
            }
        })?;
    Ok(Box::new(Native {
        queue: tx,
        settings,
        rate,
    }))
}
impl VideoEncoder for Native {
    fn dimensions(&self) -> (u32, u32) {
        (self.settings.width, self.settings.height)
    }
    fn set_rate(&mut self, rate: EncoderRate) -> Result<()> {
        rate.validate()?;
        self.rate = rate;
        Ok(())
    }
    fn encode(&mut self, rgba: Arc<[u8]>) -> BoxFuture<'_, Result<EncodedFrame>> {
        Box::pin(async move {
            ensure!(
                rgba.len() == (self.settings.width * self.settings.height * 4) as usize,
                "invalid RGBA length"
            );
            let (reply, result) = oneshot::channel();
            if self
                .queue
                .try_send(Request {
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
        })
    }
}

// BT.709 studio range. Average all four pixels before 4:2:0 subsampling.
fn convert(rgba: &[u8], nv12: &mut [u8], width: usize, height: usize) {
    let (y, uv) = nv12.split_at_mut(width * height);
    for row in (0..height).step_by(2) {
        for col in (0..width).step_by(2) {
            let i = row * width + col;
            let (mut r, mut g, mut b) = (0, 0, 0);
            for p in [i, i + 1, i + width, i + width + 1] {
                let src = &rgba[4 * p..4 * p + 3];
                let (a, c, d) = (src[0] as i32, src[1] as i32, src[2] as i32);
                y[p] = (16 + ((47 * a + 157 * c + 16 * d + 128) >> 8)) as u8;
                r += a;
                g += c;
                b += d;
            }
            let j = row / 2 * width + col;
            uv[j] = (128 + ((-26 * r - 87 * g + 113 * b + 512) >> 10)) as u8;
            uv[j + 1] = (128 + ((112 * r - 102 * g - 10 * b + 512) >> 10)) as u8;
        }
    }
}

#[cfg(windows)]
pub async fn worker_main(hevc: bool) -> Result<()> {
    use std::io::{Read, Write};
    use worker_protocol::{self as wire, Reply, RequestRef};
    let mut input = std::io::stdin().lock();
    let mut output = std::io::stdout().lock();
    let mut scratch = Vec::new();
    let mut encoder: Option<Box<dyn VideoEncoder>> = None;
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
                RequestRef::Frame { pixels, rate } => {
                    let encoder = encoder.as_mut().context("missing encoder")?;
                    encoder.set_rate(rate)?;
                    let frame = encoder.encode(pixels.into()).await?;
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
