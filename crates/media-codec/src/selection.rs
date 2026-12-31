use crate::{CodecCapability, VideoCodec};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EncoderBackend {
    #[serde(rename = "openh264")]
    OpenH264,
    #[serde(rename = "turbojpeg")]
    TurboJpeg,
    Vaapi,
    Nvenc,
    Amf,
    #[serde(rename = "videotoolbox")]
    VideoToolbox,
    Qsv,
    X264,
}
impl EncoderBackend {
    pub const HARDWARE: [Self; 5] = [
        Self::Nvenc,
        Self::Vaapi,
        Self::Qsv,
        Self::Amf,
        Self::VideoToolbox,
    ];
    pub fn id(self) -> &'static str {
        match self {
            Self::OpenH264 => "openh264",
            Self::X264 => "x264",
            Self::TurboJpeg => "turbojpeg",
            Self::Vaapi => "vaapi",
            Self::Nvenc => "nvenc",
            Self::Amf => "amf",
            Self::VideoToolbox => "videotoolbox",
            Self::Qsv => "qsv",
        }
    }
    /// The OpenH264 ABI normalizes the rate-control parameter to 60.
    /// This is not a capture, submission, or presentation interval.
    pub fn codec_clock(self, requested: u32) -> u32 {
        match self {
            Self::OpenH264 => requested.min(60),
            _ => requested,
        }
    }
    pub fn is_hardware(self) -> bool {
        !matches!(self, Self::OpenH264 | Self::X264 | Self::TurboJpeg)
    }
    pub fn supported_platform(self) -> bool {
        match self {
            Self::Vaapi => cfg!(target_os = "linux"),
            Self::X264 => cfg!(system_x264),
            Self::Nvenc | Self::Amf => cfg!(any(target_os = "linux", target_os = "windows")),
            Self::VideoToolbox => cfg!(target_os = "macos"),
            Self::Qsv => cfg!(target_os = "windows"),
            _ => true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BackendPreference {
    #[default]
    Auto,
    Software,
    Vaapi,
    Nvenc,
    Amf,
    #[serde(rename = "videotoolbox")]
    VideoToolbox,
    Qsv,
}
impl BackendPreference {
    pub fn requested_backend(self) -> Option<EncoderBackend> {
        match self {
            Self::Auto => None,
            Self::Software => Some(EncoderBackend::OpenH264),
            Self::Vaapi => Some(EncoderBackend::Vaapi),
            Self::Nvenc => Some(EncoderBackend::Nvenc),
            Self::Amf => Some(EncoderBackend::Amf),
            Self::VideoToolbox => Some(EncoderBackend::VideoToolbox),
            Self::Qsv => Some(EncoderBackend::Qsv),
        }
    }
}

pub fn valid_avc_codec(value: &str) -> bool {
    value.strip_prefix("avc1.").is_some_and(|profile| {
        profile.len() == 6 && profile.bytes().all(|byte| byte.is_ascii_hexdigit())
    })
}

/// Per-controller choices. A failing HEVC profile does not rule out AVC on
/// the same device. A rejected AVC backend stays excluded across transports.
#[derive(Clone, Default)]
pub struct EncoderSelection {
    pub preference: BackendPreference,
    rejected: Vec<EncoderBackend>,
    rejected_hevc: Vec<EncoderBackend>,
}

impl EncoderSelection {
    pub fn reject(&mut self, backend: EncoderBackend, hevc: bool) {
        let list = if hevc {
            &mut self.rejected_hevc
        } else {
            &mut self.rejected
        };
        if !list.contains(&backend) {
            list.push(backend);
        }
    }

    pub fn h264(&self, capabilities: &[CodecCapability]) -> Option<EncoderBackend> {
        choose_h264_backend(self.preference, capabilities, &self.rejected)
    }

    // VA-API emits Main (CABAC). Keep Baseline independently negotiable.
    pub(crate) fn avc_profiles(&self, capabilities: &[CodecCapability]) -> AvcProfiles {
        let selected = self.h264(capabilities);
        if selected != Some(EncoderBackend::Vaapi) {
            return AvcProfiles {
                baseline: selected,
                main: None,
            };
        }
        let mut baseline = self.clone();
        baseline.reject(EncoderBackend::Vaapi, false);
        AvcProfiles {
            baseline: baseline.h264(capabilities),
            main: selected,
        }
    }

    pub(crate) fn hevc_candidates(&self) -> impl Iterator<Item = EncoderBackend> + '_ {
        let mut candidates = EncoderBackend::HARDWARE;
        candidates.sort_by_key(|&backend| Some(backend) != self.preference.requested_backend());
        candidates.into_iter().filter(|backend| {
            backend.supported_platform()
                && !self.rejected.contains(backend)
                && !self.rejected_hevc.contains(backend)
                && !(*backend == EncoderBackend::Amf && cfg!(target_os = "linux"))
        })
    }
}

pub struct AvcProfiles {
    pub baseline: Option<EncoderBackend>,
    pub main: Option<EncoderBackend>,
}

/// Only select complete successful probes. Exclusions are per connection, so a
/// failed driver or rejected browser profile is not retried in a fallback loop.
pub fn choose_h264_backend(
    preference: BackendPreference,
    capabilities: &[CodecCapability],
    excluded: &[EncoderBackend],
) -> Option<EncoderBackend> {
    let usable = |backend: EncoderBackend| {
        !excluded.contains(&backend)
            && capabilities.iter().any(|cap| {
                cap.backend == backend.id()
                    && cap.codec == VideoCodec::H264
                    && cap.hardware == backend.is_hardware()
                    && cap.available
                    && cap.reason.is_none()
                    && cap.codec_string.as_deref().is_some_and(valid_avc_codec)
            })
    };
    if let Some(backend) = preference.requested_backend()
        && backend.is_hardware()
        && usable(backend)
    {
        return Some(backend);
    }
    // A failed manual choice (or a saved legacy software preference) must not
    // bypass another verified hardware encoder. Software is the final fallback.
    if let Some(backend) = EncoderBackend::HARDWARE.into_iter().find(|&b| usable(b)) {
        return Some(backend);
    }
    [EncoderBackend::X264, EncoderBackend::OpenH264]
        .into_iter()
        .find(|&b| usable(b))
}
