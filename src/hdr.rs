//! HDR capture always supplies a separate SDR representation for previews,
//! JPEG, older clients, and recovery after a failed high-depth encode.
use crate::backend::Frame;
use anyhow::{Context, Result, ensure};
use media_codec::EncodedFrame;
use std::{path::PathBuf, process::Stdio, sync::OnceLock, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStderr, ChildStdin, ChildStdout, Command},
};

pub const CODEC: &str = "hev1.2.4.L153.B0";

pub fn ffmpeg() -> Option<&'static PathBuf> {
    static EXE: OnceLock<Option<PathBuf>> = OnceLock::new();
    EXE.get_or_init(|| {
        std::env::var_os("LIGHTOS_REMOTE_HDR_FFMPEG")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute() && p.is_file())
    })
    .as_ref()
}

#[cfg(any(windows, target_os = "macos"))]
pub fn linear(width: u32, height: u32, stride: usize, source: &[u8], white: f32) -> Result<Frame> {
    // scRGB / extended linear sRGB use Rec.709 primaries. Convert linear light
    // to Rec.2020 before applying ST 2084. Store full-range X2RGB10LE.
    static HALF: OnceLock<Vec<f32>> = OnceLock::new();
    static PQ: OnceLock<Vec<u32>> = OnceLock::new();
    static SDR: OnceLock<Vec<u8>> = OnceLock::new();
    let half = HALF.get_or_init(|| {
        (0..=65535u32)
            .map(|bits| {
                let m = (bits & 1023) as f32 / 1024.;
                let e = ((bits >> 10) & 31) as i32;
                let sign = if bits & 32768 == 0 { 1. } else { -1. };
                sign * match e {
                    0 => m * 2f32.powi(-14),
                    31 => 0.,
                    _ => (1. + m) * 2f32.powi(e - 15),
                }
            })
            .collect()
    });
    let pq = PQ.get_or_init(|| {
        (0..=65535)
            .map(|n| {
                let v = (n as f32 / 65535.).powf(2610. / 16384.);
                (((3424. / 4096. + 2413. / 128. * v) / (1. + 2392. / 128. * v)).powf(2523. / 32.)
                    * 1023.)
                    .round() as u32
            })
            .collect()
    });
    let sdr = SDR.get_or_init(|| {
        half.iter()
            .map(|&v| {
                let v = v.clamp(0., 1.);
                let v = if v <= 0.0031308 {
                    12.92 * v
                } else {
                    1.055 * v.powf(1. / 2.4) - 0.055
                };
                (255. * v).round() as u8
            })
            .collect()
    });
    let row = width as usize * 8;
    ensure!(
        width > 0
            && height > 0
            && stride >= row
            && stride
                .checked_mul(height as usize)
                .is_some_and(|n| n <= source.len()),
        "invalid HDR capture stride"
    );
    let len = width as usize * height as usize * 4;
    let mut rgba = Vec::with_capacity(len);
    let mut rgb10 = Vec::with_capacity(len);
    let code = |linear: f32| pq[((linear * white * 6.5535).round() as usize).min(65535)];
    for line in source.chunks_exact(stride).take(height as usize) {
        for pixel in line[..row].as_chunks::<8>().0 {
            let [r, g, b] =
                [0, 2, 4].map(|i| u16::from_le_bytes([pixel[i], pixel[i + 1]]) as usize);
            rgba.extend_from_slice(&[sdr[r], sdr[g], sdr[b], 255]);
            let (r, g, b) = (half[r], half[g], half[b]);
            let rgb = code(0.627404 * r + 0.329283 * g + 0.043313 * b) << 20
                | code(0.069097 * r + 0.91954 * g + 0.011363 * b) << 10
                | code(0.016391 * r + 0.088013 * g + 0.895596 * b);
            rgb10.extend_from_slice(&rgb.to_le_bytes());
        }
    }
    let mut frame = Frame::new(width, height, rgba.into());
    frame.hdr = Some(rgb10.into());
    Ok(frame)
}

#[cfg(all(target_os = "linux", feature = "portal"))]
pub fn packed(width: u32, height: u32, stride: usize, data: &[u8], pq: bool) -> Frame {
    static LINEAR: OnceLock<Vec<f32>> = OnceLock::new();
    let decode = LINEAR.get_or_init(|| {
        (0..1024)
            .map(|n| {
                let v = (n as f32 / 1023.).powf(32. / 2523.);
                ((v - 3424. / 4096.).max(0.) / (2413. / 128. - 2392. / 128. * v))
                    .powf(16384. / 2610.)
                    * 10000.
                    / 203.
            })
            .collect()
    });
    let len = width as usize * height as usize * 4;
    let mut sdr = Vec::with_capacity(len);
    let mut rgb10 = Vec::with_capacity(if pq { len } else { 0 });
    for line in data.chunks(stride).take(height as usize) {
        let row = &line[..width as usize * 4];
        if pq {
            rgb10.extend_from_slice(row);
        }
        for pixel in row.as_chunks::<4>().0 {
            let packed = u32::from_le_bytes(*pixel);
            let channels = [20, 10, 0].map(|shift| ((packed >> shift) & 1023u32) as usize);
            let rgb = if pq {
                let [r, g, b] = channels.map(|v| decode[v]);
                [
                    1.66049 * r - 0.58764 * g - 0.07285 * b,
                    -0.12455 * r + 1.1329 * g - 0.00835 * b,
                    -0.01815 * r - 0.10058 * g + 1.11873 * b,
                ]
                .map(|v| (v.clamp(0., 1.).powf(1. / 2.2) * 255.).round() as u8)
            } else {
                channels.map(|v| (v >> 2) as u8)
            };
            sdr.extend_from_slice(&rgb);
            sdr.push(255);
        }
    }
    let mut frame = Frame::new(width, height, sdr.into());
    if pq {
        frame.hdr = Some(rgb10.into());
    }
    frame
}

// One child per negotiated stream. The framecrc tee branch emits a packet
// length before the matching Annex B payload, avoiding read-ahead or waiting
// for another frame on an idle desktop. No frame files or shell commands.
pub struct Encoder {
    _child: Child,
    input: ChildStdin,
    data: ChildStdout,
    sizes: BufReader<ChildStderr>,
    source: (u32, u32),
    target: (u32, u32),
    first: bool,
}
impl Encoder {
    fn start(
        source: (u32, u32),
        target: (u32, u32),
        fps: u32,
        bitrate: Option<u32>,
    ) -> Result<Self> {
        let (w, h) = target;
        ensure!(
            w.is_multiple_of(2)
                && h.is_multiple_of(2)
                && w >= 64
                && h >= 64
                && u64::from(w) * u64::from(h) <= 3840 * 2160,
            "unsupported Main10 dimensions"
        );
        let mut cmd = Command::new(ffmpeg().context("HDR encoder unavailable")?);
        #[cfg(windows)]
        cmd.creation_flags(0x08000000);
        let size = format!("{}x{}", source.0, source.1);
        let rate = fps.max(1).to_string();
        let filter =
            format!("scale={w}:{h}:out_color_matrix=bt2020:out_range=tv,format=yuv420p10le");
        // Some builds do not propagate the outer FFmpeg color options into
        // the HEVC sequence header. Set libx265's VUI fields explicitly.
        let x265 = concat!(
            "log-level=error:repeat-headers=1:annexb=1:bframes=0:rc-lookahead=0:",
            "frame-threads=1:scenecut=0:keyint=120:open-gop=0:hdr10=1:",
            "colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc"
        );
        cmd.kill_on_drop(true)
            .args(["-nostdin", "-nostats", "-v", "error"])
            .args(["-f", "rawvideo", "-pixel_format", "x2rgb10le"])
            .args(["-video_size", &size, "-framerate", &rate])
            .args(["-probesize", "32", "-analyzeduration", "0", "-i", "pipe:0"])
            .args(["-map", "0:v:0", "-vf", &filter])
            .args(["-c:v", "libx265", "-profile:v", "main10"])
            .args(["-preset", "ultrafast", "-tune", "zerolatency"]);
        if let Some(bps) = bitrate {
            cmd.arg("-b:v").arg(bps.to_string());
        }
        let mut child = cmd
            .args(["-color_primaries", "bt2020", "-color_trc", "smpte2084"])
            .args([
                "-colorspace",
                "bt2020nc",
                "-color_range",
                "tv",
                "-x265-params",
                x265,
            ])
            .args([
                "-f",
                "tee",
                "[f=framecrc:flush_packets=1]pipe:2|[f=hevc:flush_packets=1]pipe:1",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        Ok(Self {
            input: child.stdin.take().unwrap(),
            data: child.stdout.take().unwrap(),
            sizes: BufReader::new(child.stderr.take().unwrap()),
            _child: child,
            source,
            target,
            first: true,
        })
    }
    pub async fn encode(
        slot: &mut Option<Self>,
        frame: &Frame,
        target: (u32, u32),
        fps: u32,
        bitrate: Option<u32>,
    ) -> Result<EncodedFrame> {
        let source = (frame.width, frame.height);
        let pixels = frame.hdr.as_deref().context("HDR source changed")?;
        ensure!(
            pixels.len() == source.0 as usize * source.1 as usize * 4,
            "short 10-bit buffer"
        );
        if slot
            .as_ref()
            .is_none_or(|e| e.source != source || e.target != target)
        {
            *slot = Some(Self::start(source, target, fps, bitrate)?);
        }
        let encoder = slot.as_mut().unwrap();
        tokio::time::timeout(Duration::from_secs(3), encoder.packet(pixels)).await?
    }
    async fn packet(&mut self, pixels: &[u8]) -> Result<EncodedFrame> {
        self.input.write_all(pixels).await?;
        let len = loop {
            let mut line = String::new();
            ensure!(
                self.sizes.read_line(&mut line).await? != 0,
                "Main10 encoder stopped"
            );
            if !line.starts_with('#')
                && let Some(n) = line
                    .split(',')
                    .nth(4)
                    .and_then(|n| n.trim().parse::<usize>().ok())
            {
                break n;
            }
        };
        ensure!((6..=32 * 1024 * 1024).contains(&len), "invalid access unit");
        let mut data = vec![0; len];
        self.data.read_exact(&mut data).await?;
        let key = data
            .windows(4)
            .any(|b| b[..3] == [0, 0, 1] && matches!((b[3] >> 1) & 63, 19..=21));
        ensure!(
            !self.first || key,
            "Main10 encoder did not start with a random access frame"
        );
        self.first = false;
        Ok(EncodedFrame {
            data,
            key,
            codec: Some(CODEC.into()),
        })
    }
}
