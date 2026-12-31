//! Encoder implementations and runtime availability, independent of capture and network policy.
mod capabilities;
pub use capabilities::CapabilityCache;
mod hardware;
#[cfg(any(windows, target_os = "linux"))]
mod native;
#[cfg(windows)]
pub use native::worker_main;
fn hevc_sync(packet: &[u8]) -> bool {
    packet
        .windows(4)
        .any(|n| n[..3] == [0, 0, 1] && matches!((n[3] >> 1) & 63, 16..=21))
}

#[cfg(target_os = "linux")]
mod dmabuf;
#[cfg(target_os = "linux")]
pub use dmabuf::NativePixelBuffer;
mod jpeg;
mod openh264;
mod scaling;
#[cfg(target_os = "macos")]
pub mod videotoolbox;
#[cfg(system_x264)]
mod x264;
#[cfg(target_os = "macos")]
pub use videotoolbox::NativePixelBuffer;
#[cfg(windows)]
pub mod texture;
#[cfg(windows)]
pub use texture::NativePixelBuffer;
mod selection;
pub use scaling::{RgbaScaler, fit_dimensions};
pub mod worker_protocol;
pub use hardware::{HardwareEncoders, WorkerDeadlines};
pub use selection::{
    AvcProfiles, BackendPreference, EncoderBackend, EncoderSelection, choose_h264_backend,
};

use anyhow::{Context, Result};
use futures_util::future::BoxFuture;
pub use jpeg::encode_jpeg;
pub use openh264::{EncodedFrame, H264Encoder, h264_packet_info};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum VideoCodec {
    H264,
    Jpeg,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct EncoderSettings {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    pub quality: u8,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct EncoderRate {
    pub bitrate_bps: u32,
    pub fps: u32,
}
impl EncoderRate {
    pub fn validate(self) -> Result<()> {
        anyhow::ensure!((1..=1_000).contains(&self.fps), "invalid native frame rate");
        anyhow::ensure!(
            (1_000..=100_000_000).contains(&self.bitrate_bps),
            "invalid native bitrate"
        );
        Ok(())
    }
}
pub fn default_bitrate(width: u32, height: u32) -> u32 {
    (u64::from(width) * u64::from(height) * 3).clamp(600_000, 18_000_000) as u32
}

/// Preserve the existing per-frame budget when enabling a high-refresh source.
pub fn default_bitrate_for_fps(width: u32, height: u32, fps: u32) -> u32 {
    (u64::from(default_bitrate(width, height)) * u64::from(fps.max(60)) / 60).min(80_000_000) as u32
}

#[derive(Clone, Debug, Serialize)]
pub struct CodecCapability {
    pub codec: VideoCodec,
    pub backend: &'static str,
    pub hardware: bool,
    pub available: bool,
    pub reason: Option<String>,
    pub dynamic_quality: bool,
    pub dynamic_bitrate: bool,
    pub codec_string: Option<String>,
    pub rate_update: &'static str,
}

/// Read-only packed Linux capture. The compositor may write this slot
/// again only after its last reader releases the mapping.
#[cfg(target_os = "linux")]
#[derive(Clone, Debug)]
pub struct ShmPixels {
    pub map: Arc<memmap2::Mmap>,
    pub bgra: bool,
    pub opaque: bool,
}

#[cfg(target_os = "linux")]
impl ShmPixels {
    pub fn rgba(&self) -> Arc<[u8]> {
        let mut data: Arc<[u8]> = Arc::from(&self.map[..]);
        let bytes = Arc::get_mut(&mut data).expect("fresh capture copy");
        for pixel in bytes.as_chunks_mut::<4>().0 {
            if self.bgra {
                pixel.swap(0, 2);
            }
            if self.opaque {
                pixel[3] = 255;
            }
        }
        data
    }
}

pub trait VideoEncoder: Send {
    #[cfg(target_os = "linux")]
    fn encode_shm(
        &mut self,
        _pixels: ShmPixels,
        _size: (u32, u32),
    ) -> BoxFuture<'_, Result<EncodedFrame>> {
        Box::pin(async { anyhow::bail!("mapped source unsupported") })
    }

    /// Request a random access frame without losing rate control or the GPU
    /// context. Return false if the caller must reopen the encoder instead.
    fn request_keyframe(&mut self) -> bool {
        false
    }
    fn accepts_native(&self) -> bool {
        false
    }
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    fn encode_native(&mut self, _pixels: NativePixelBuffer) -> BoxFuture<'_, Result<EncodedFrame>> {
        Box::pin(async { anyhow::bail!("native pixels are unsupported") })
    }
    #[cfg(target_os = "linux")]
    fn encode_source(
        &mut self,
        _rgba: Arc<[u8]>,
        _size: (u32, u32),
    ) -> BoxFuture<'_, Result<EncodedFrame>> {
        Box::pin(async { anyhow::bail!("GPU resizing unavailable") })
    }
    fn set_rate(&mut self, _rate: EncoderRate) -> Result<()> {
        anyhow::bail!("encoder does not support dynamic bitrate changes")
    }
    fn set_quality(&mut self, _quality: u8) -> Result<()> {
        anyhow::bail!("encoder does not support dynamic quality changes")
    }
    fn dimensions(&self) -> (u32, u32);
    fn encode(&mut self, pixels: Arc<[u8]>) -> BoxFuture<'_, Result<EncodedFrame>>;
}

pub trait EncoderFactory: Send + Sync {
    fn create(&self, codec: VideoCodec, settings: EncoderSettings)
    -> Result<Box<dyn VideoEncoder>>;
    /// A real bounded test frame, rather than assuming a compiled backend works.
    fn probe(&self) -> BoxFuture<'_, Vec<CodecCapability>>;
}

pub struct SoftwareEncoders;

impl VideoEncoder for H264Encoder {
    #[cfg(target_os = "linux")]
    fn encode_shm(
        &mut self,
        pixels: ShmPixels,
        size: (u32, u32),
    ) -> BoxFuture<'_, Result<EncodedFrame>> {
        Box::pin(self.encode_packed(openh264::Packed::Mapped(pixels), size))
    }

    #[cfg(target_os = "linux")]
    fn encode_source(
        &mut self,
        rgba: Arc<[u8]>,
        size: (u32, u32),
    ) -> BoxFuture<'_, Result<EncodedFrame>> {
        Box::pin(self.encode_rgba(rgba, size))
    }
    fn request_keyframe(&mut self) -> bool {
        self.force_idr()
    }
    fn set_rate(&mut self, rate: EncoderRate) -> Result<()> {
        H264Encoder::set_rate(self, rate)
    }
    fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }
    fn encode(&mut self, pixels: Arc<[u8]>) -> BoxFuture<'_, Result<EncodedFrame>> {
        Box::pin(self.encode_shared(pixels))
    }
}

struct JpegEncoder {
    settings: EncoderSettings,
}
impl VideoEncoder for JpegEncoder {
    fn set_quality(&mut self, quality: u8) -> Result<()> {
        anyhow::ensure!((1..=100).contains(&quality), "invalid JPEG quality");
        self.settings.quality = quality;
        Ok(())
    }
    fn dimensions(&self) -> (u32, u32) {
        (self.settings.width, self.settings.height)
    }
    fn encode(&mut self, pixels: Arc<[u8]>) -> BoxFuture<'_, Result<EncodedFrame>> {
        let settings = self.settings;
        Box::pin(async move {
            let data = tokio::task::spawn_blocking(move || {
                encode_jpeg(settings.width, settings.height, &pixels, settings.quality)
            })
            .await??;
            Ok(EncodedFrame {
                data: data.to_vec(),
                key: true,
                codec: Some("jpeg".into()),
            })
        })
    }
}

impl SoftwareEncoders {
    pub fn h264(
        &self,
        backend: EncoderBackend,
        settings: EncoderSettings,
    ) -> Result<Box<dyn VideoEncoder>> {
        anyhow::ensure!(
            matches!(backend, EncoderBackend::OpenH264 | EncoderBackend::X264)
                && backend.supported_platform(),
            "unsupported software AVC backend"
        );
        Ok(Box::new(H264Encoder::with_backend(
            settings.width,
            settings.height,
            settings.fps,
            backend,
        )?))
    }
}
impl EncoderFactory for SoftwareEncoders {
    fn create(
        &self,
        codec: VideoCodec,
        settings: EncoderSettings,
    ) -> Result<Box<dyn VideoEncoder>> {
        match codec {
            VideoCodec::H264 => Ok(Box::new(H264Encoder::new(
                settings.width,
                settings.height,
                settings.fps,
            )?)),
            VideoCodec::Jpeg => {
                anyhow::ensure!(
                    (1..=16384).contains(&settings.width) && (1..=16384).contains(&settings.height),
                    "invalid JPEG dimensions"
                );
                anyhow::ensure!(
                    (1..=100).contains(&settings.quality),
                    "invalid JPEG quality"
                );
                Ok(Box::new(JpegEncoder { settings }))
            }
        }
    }
    fn probe(&self) -> BoxFuture<'_, Vec<CodecCapability>> {
        Box::pin(async move {
            let settings = EncoderSettings {
                width: 640,
                height: 360,
                fps: 30,
                quality: 75,
            };
            let pixels: Arc<[u8]> = vec![128; 640 * 360 * 4].into();
            let mut capabilities = Vec::new();
            for (codec, backend, dynamic_quality) in [
                (VideoCodec::H264, "openh264", false),
                (VideoCodec::Jpeg, "turbojpeg", true),
                #[cfg(system_x264)]
                (VideoCodec::H264, "x264", false),
            ] {
                let result = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                    let mut encoder = if backend == "x264" {
                        self.h264(EncoderBackend::X264, settings)?
                    } else {
                        self.create(codec, settings)?
                    };
                    let encoded = encoder.encode(pixels.clone()).await?;
                    anyhow::ensure!(
                        !encoded.data.is_empty() && encoded.key,
                        "codec test frame is not independently decodable"
                    );
                    let codec_string = encoded.codec.clone();
                    let dynamic_bitrate = if codec == VideoCodec::H264 {
                        if encoder
                            .set_rate(EncoderRate {
                                bitrate_bps: 300_000,
                                fps: 15,
                            })
                            .is_ok()
                        {
                            encoder.encode(pixels.clone()).await.is_ok()
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    Ok::<_, anyhow::Error>((dynamic_bitrate, codec_string))
                })
                .await
                .context("codec probe timed out")
                .and_then(std::convert::identity);
                capabilities.push(CodecCapability {
                    codec,
                    backend,
                    hardware: false,
                    available: result.is_ok(),
                    dynamic_bitrate: result.as_ref().is_ok_and(|(supported, _)| *supported),
                    codec_string: result
                        .as_ref()
                        .ok()
                        .and_then(|(_, profile)| profile.clone()),
                    rate_update: if codec == VideoCodec::H264 {
                        "live"
                    } else {
                        "none"
                    },
                    reason: result.err().map(|e| format!("{e:#}")),
                    dynamic_quality,
                });
            }
            capabilities
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn factory_encodes_real_frames_for_both_software_backends() {
        let settings = EncoderSettings {
            width: 640,
            height: 360,
            fps: 30,
            quality: 75,
        };
        for codec in [VideoCodec::H264, VideoCodec::Jpeg] {
            let mut encoder = SoftwareEncoders.create(codec, settings).unwrap();
            assert_eq!(encoder.dimensions(), (640, 360));
            let encoded = encoder
                .encode(vec![128; 640 * 360 * 4].into())
                .await
                .unwrap();
            assert!(encoded.key);
            match codec {
                VideoCodec::Jpeg => {
                    let image = image::load_from_memory(&encoded.data).unwrap();
                    assert_eq!((image.width(), image.height()), (640, 360));
                }
                VideoCodec::H264 => assert!(encoded.codec.unwrap().starts_with("avc1.")),
            }
        }
    }
    #[tokio::test]
    async fn availability_is_backed_by_real_encoding_and_explicit_backend_metadata() {
        let capabilities = SoftwareEncoders.probe().await;
        assert_eq!(capabilities.len(), 2 + usize::from(cfg!(system_x264)));
        assert!(
            capabilities[..2]
                .iter()
                .all(|c| c.available && !c.hardware && c.reason.is_none())
        );
        #[cfg(system_x264)]
        if capabilities[2].available {
            let settings = EncoderSettings {
                width: 640,
                height: 360,
                fps: 180,
                quality: 85,
            };
            let mut encoder = SoftwareEncoders
                .h264(EncoderBackend::X264, settings)
                .unwrap();
            let mut decoder = ::openh264::decoder::Decoder::new().unwrap();
            for index in 0..24 {
                encoder
                    .set_rate(EncoderRate {
                        fps: 180,
                        bitrate_bps: if index < 8 { 8_000_000 } else { 4_000_000 },
                    })
                    .unwrap();
                if index == 16 {
                    assert!(encoder.request_keyframe());
                }
                let mut rgba = vec![128; 640 * 360 * 4];
                rgba[index * 640 * 4..(index + 1) * 640 * 4].fill(0);
                let encoded = if index < 12 {
                    encoder.encode(rgba.into()).await.unwrap()
                } else if index < 20 {
                    let mut source = vec![128; 1280 * 720 * 4];
                    source[index * 1280 * 4..(index + 1) * 1280 * 4].fill(255);
                    encoder
                        .encode_source(source.into(), (1280, 720))
                        .await
                        .unwrap()
                } else {
                    let mut map = memmap2::MmapMut::map_anon(1280 * 720 * 4).unwrap();
                    let bgra = index % 2 == 0;
                    let red = if bgra { [0, 0, 255, 0] } else { [255, 0, 0, 0] };
                    for pixel in map.as_chunks_mut::<4>().0 {
                        *pixel = red;
                    }
                    let pixels = ShmPixels {
                        map: Arc::new(map.make_read_only().unwrap()),
                        bgra,
                        opaque: true,
                    };
                    assert_eq!(&pixels.rgba()[..4], &[255, 0, 0, 255]);
                    encoder.encode_shm(pixels, (1280, 720)).await.unwrap()
                };
                assert_eq!(encoded.key, index == 0 || index == 16);
                let image = decoder.decode(&encoded.data).unwrap().unwrap();
                if index >= 20 {
                    use ::openh264::formats::YUVSource;
                    // Both packed layouts encode limited-range BT.709 red.
                    assert!((57..=69).contains(&image.y()[0]));
                    assert!(image.v()[0] > 210);
                }
            }
        }
        assert!(!capabilities[0].dynamic_quality);
        assert!(capabilities[0].dynamic_bitrate);
        assert!(!capabilities[1].dynamic_bitrate);
        assert!(capabilities[1].dynamic_quality);
    }
    #[tokio::test]
    async fn dynamic_quality_is_explicit_and_matches_backend_capability() {
        let settings = EncoderSettings {
            width: 640,
            height: 360,
            fps: 30,
            quality: 75,
        };
        let mut jpeg = SoftwareEncoders.create(VideoCodec::Jpeg, settings).unwrap();
        let pixels: Arc<[u8]> = (0..640 * 360 * 4)
            .map(|i| (i % 251) as u8)
            .collect::<Vec<_>>()
            .into();
        let first = jpeg.encode(pixels.clone()).await.unwrap();
        jpeg.set_quality(30).unwrap();
        let second = jpeg.encode(pixels).await.unwrap();
        assert_ne!(first.data, second.data);
        assert!(jpeg.set_quality(0).is_err());
        let mut h264 = SoftwareEncoders.create(VideoCodec::H264, settings).unwrap();
        assert!(h264.set_quality(30).is_err());
    }
    #[test]
    fn factory_rejects_unsupported_h264_dimensions_and_invalid_jpeg_quality() {
        let settings = EncoderSettings {
            width: 321,
            height: 200,
            fps: 30,
            quality: 0,
        };
        assert!(SoftwareEncoders.create(VideoCodec::H264, settings).is_err());
        assert!(SoftwareEncoders.create(VideoCodec::Jpeg, settings).is_err());
    }
}
