use super::*;
#[path = "cuda_resize.rs"]
mod cuda_resize;
use kodecs_vaapi::{Codec, Color, encode};
use std::num::NonZeroU32;

pub(super) fn open(
    backend: EncoderBackend,
    settings: EncoderSettings,
    hevc: bool,
    mut bitrate: u32,
    device: Option<EncoderDevice>,
    packed: bool,
) -> Result<Driver> {
    if backend == EncoderBackend::Nvenc {
        let index = if let Some(EncoderDevice::Nvenc(n)) = device {
            n as usize
        } else {
            0
        };
        return nvidia(settings, hevc, bitrate, index, packed);
    }
    ensure!(
        backend == EncoderBackend::Vaapi,
        "Linux AMD and Intel GPUs use VA-API"
    );
    // Match the quality-first budget (0.045 bits/pixel/frame). Use the
    // opening rate only: later feedback updates VA-API in place and must
    // never restart the stream just to cross this threshold.
    let pixel_rate =
        u64::from(settings.width) * u64::from(settings.height) * u64::from(settings.fps);
    let max_qp = if u64::from(bitrate) * 1000 >= pixel_rate * 45 {
        43
    } else {
        44
    };
    let mut encoder = encode::Encoder::new(encode::Config {
        codec: if hevc { Codec::H265 } else { Codec::H264 },
        width: settings.width,
        height: settings.height,
        framerate: settings.fps,
        bitrate,
        gop: NonZeroU32::new(settings.fps * 5).context("invalid frame rate")?,
        device: if let Some(EncoderDevice::Vaapi(path)) = device {
            Some(path)
        } else {
            None
        },
        // VA-API starts rate control at the midpoint of these bounds. Avoid
        // a coarse first frame after a bitrate change, especially on text.
        qp: 16..=max_qp,
        color: Color::BT709,
    })?;
    let mut upload: Option<crate::dmabuf::Upload> = None;
    Ok(Box::new(move |pixels, bps, key| {
        if bps != bitrate {
            encoder.set_bitrate(bps)?;
            bitrate = bps;
        }
        match pixels {
            Surface::Bytes(input) => encoder.encode_nv12(input, key),
            Surface::Dma(buffer) => {
                buffer.wait_ready()?;
                encoder.encode_dmabuf(buffer.video_input()?, key)
            }
            Surface::Source(rgba, size) => {
                if upload.as_ref().map(|u| u.dimensions()) != Some(size) {
                    let path = encoder
                        .config()
                        .device
                        .as_deref()
                        .context("no VA render node")?;
                    upload = Some(crate::dmabuf::Upload::new(path, size)?);
                }
                encoder.encode_dmabuf(upload.as_mut().unwrap().write(rgba)?, key)
            }
        }
    }))
}

fn nvidia(
    s: EncoderSettings,
    hevc: bool,
    mut bitrate: u32,
    index: usize,
    packed: bool,
) -> Result<Driver> {
    use kodecs_nvenc::{EncodePictureParams, Encoder, EncoderInitParams, sys::nvEncodeAPI::*};
    Encoder::load().map_err(|e| anyhow::anyhow!("NVENC: {e}"))?;
    let cuda =
        cudarc::driver::CudaContext::new(index).map_err(|e| anyhow::anyhow!("CUDA: {e:?}"))?;
    let encoder = Encoder::initialize_with_cuda(cuda.clone())
        .map_err(|e| anyhow::anyhow!("NVENC initialization: {e}"))?;
    let codec = if hevc {
        NV_ENC_CODEC_HEVC_GUID
    } else {
        NV_ENC_CODEC_H264_GUID
    };
    let preset = NV_ENC_PRESET_P3_GUID;
    let tuning = NV_ENC_TUNING_INFO::NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY;
    let mut cfg = encoder.get_preset_config(codec, preset, tuning)?.presetCfg;
    cfg.gopLength = s.fps * 5;
    cfg.frameIntervalP = 1;
    cfg.rcParams.set_enableLookahead(0);
    cfg.rcParams.rateControlMode = NV_ENC_PARAMS_RC_MODE::NV_ENC_PARAMS_RC_CBR;
    cfg.rcParams.averageBitRate = bitrate;
    cfg.rcParams.maxBitRate = bitrate;
    // This union is initialized by the driver with the same GUID used for the session.
    unsafe {
        if hevc {
            cfg.profileGUID = NV_ENC_HEVC_PROFILE_MAIN_GUID;
            cfg.encodeCodecConfig.hevcConfig.set_repeatSPSPPS(1);
        } else {
            cfg.profileGUID = NV_ENC_H264_PROFILE_BASELINE_GUID;
            // Signal zero frame reordering even if an idle desktop produces
            // only the initial IDR. Keep this in sync with Windows NVENC.
            cfg.rcParams.set_zeroReorderDelay(1);
            cfg.encodeCodecConfig
                .h264Config
                .h264VUIParameters
                .bitstreamRestrictionFlag = 1;
            cfg.encodeCodecConfig.h264Config.set_repeatSPSPPS(1);
        }
    }
    let mut init = EncoderInitParams::new(codec, s.width, s.height);
    init.preset_guid(preset)
        .tuning_info(tuning)
        .framerate(s.fps, 1)
        .enable_picture_type_decision();
    unsafe { init.encode_config(cfg) };
    let mut session = encoder.start_session(
        if packed {
            NV_ENC_BUFFER_FORMAT::NV_ENC_BUFFER_FORMAT_ABGR
        } else {
            NV_ENC_BUFFER_FORMAT::NV_ENC_BUFFER_FORMAT_NV12
        },
        init,
    )?;
    let mut buffers = Some((
        session.create_input_buffer()?,
        session.create_output_bitstream()?,
    ));
    let mut scaler = None;
    let mut sequence = 0;
    Ok(Box::new(move |pixels, bps, key| {
        if bps != bitrate {
            session.reconfigure(bps)?;
            bitrate = bps;
        }
        sequence += 1;
        let params = EncodePictureParams {
            input_timestamp: sequence,
            force_idr: key,
        };
        if let Surface::Source(bytes, size) = pixels {
            ensure!(packed, "CUDA resize requires packed ABGR");
            if scaler.is_none() {
                scaler = Some(cuda_resize::Scaler::new(
                    &cuda, &session, s.width, s.height,
                )?);
            }
            return scaler
                .as_mut()
                .unwrap()
                .encode(&mut session, bytes, size, params);
        }
        let Surface::Bytes(pixels) = pixels else {
            anyhow::bail!("NVENC requires packed input")
        };
        let (mut input, output) = buffers.take().context("NVENC failed to return buffers")?;
        {
            let mut lock = input.lock()?;
            let pitch = lock.pitch() as usize;
            lock.write_rows(
                0,
                pitch,
                pixels,
                s.width as usize * if packed { 4 } else { 1 },
                if packed {
                    s.height as usize
                } else {
                    s.height as usize * 3 / 2
                },
            )?;
        }
        let frame = session
            .encode_picture(input, output, params)
            .map_err(|e| e.error)?
            .context("NVENC unexpectedly buffered frame")?;
        let (data, _, input, output) = frame.finish()?;
        buffers = Some((input, output));
        Ok(data)
    }))
}
