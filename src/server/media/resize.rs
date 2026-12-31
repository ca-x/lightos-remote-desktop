//! An NVENC driver can take several hundred milliseconds to create a new
//! encoding session. Keep the live stream flowing while one replacement
//! initializes. Never queue a picture for presentation across the switch.
use super::*;
use tokio::sync::oneshot;

pub(super) struct Pending {
    target: (u32, u32),
    task: tokio::task::JoinHandle<()>,
    reply: oneshot::Receiver<anyhow::Result<Box<dyn VideoEncoder>>>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        // The dedicated child is kill-on-drop, including on privacy changes.
        self.task.abort();
    }
}

impl Pending {
    pub fn ready(&self) -> bool {
        !self.reply.is_empty()
    }
}

impl Media<'_> {
    pub(super) fn staged_size(
        &mut self,
        frame: &backend::Frame,
        target: (u32, u32),
        moving: bool,
    ) -> (u32, u32) {
        let Some(link) = self.rtc.as_ref().filter(|link| link.live) else {
            self.resize = None;
            return target;
        };
        let Some(current) = self.pipeline.encoder.as_ref().filter(|e| {
            self.pipeline.selected == Some(EncoderBackend::Nvenc)
                && e.accepts_native()
                && e.dimensions() != target
                && self.metrics.source_size == Some((frame.width, frame.height))
                && matches!(
                    self.strategy,
                    SchedulingStrategy::Auto | SchedulingStrategy::RefreshFirst
                )
        }) else {
            self.resize = None;
            return target;
        };
        let previous = current.dimensions();
        if let Some(pending) = self.resize.as_mut().filter(|p| p.target == target) {
            let prepared = pending.reply.try_recv();
            if matches!(prepared, Err(oneshot::error::TryRecvError::Empty)) {
                return previous;
            }
            self.resize = None;
            match prepared {
                Ok(Ok(encoder)) => self.pipeline.encoder = Some(encoder),
                _ => {
                    // The device may only allow one session. Release the old
                    // context first and use the ordinary serial open path.
                    self.pipeline.encoder = None;
                }
            }
            self.pipeline.codec = None;
            return target;
        }
        self.resize = None;
        let Some(surface) = frame.native.clone().filter(|_| moving) else {
            return target;
        };
        let (width, height) = target;
        let settings = EncoderSettings {
            width,
            height,
            fps: self.nominal_fps(),
            quality: self.state.config.quality,
        };
        let (id, hevc) = (link.id, link.hevc);
        let mut rate = link.rate(width, height, settings.fps, None, self.strategy);
        if let Some(profile) = self.profile {
            rate.bitrate_bps = profile.bitrate_bps;
        }
        let hardware = self.pipeline.hardware.clone();
        let events = self.events.media.clone();
        let (send, reply) = oneshot::channel();
        let task = tokio::spawn(async move {
            let prepare = async {
                let mut encoder = hardware.create_format(EncoderBackend::Nvenc, settings, hevc)?;
                encoder.set_rate(rate)?;
                // The native driver is lazy. Prime with a real, authorized
                // surface. Discard that output, then force the *latest* capture
                // to start an independent prediction chain on this encoder.
                let probe = encoder.encode_native(surface).await?;
                anyhow::ensure!(
                    probe.key
                        && !probe.data.is_empty()
                        && encoder.accepts_native()
                        && encoder.request_keyframe(),
                    "new NVENC surface unavailable"
                );
                anyhow::Ok(encoder)
            };
            let result = tokio::time::timeout(Duration::from_secs(2), prepare)
                .await
                .map_err(anyhow::Error::from)
                .and_then(std::convert::identity);
            if send.send(result).is_ok() {
                // Wake a newly idle desktop as well as a moving one.
                let _ = events.send((id, rtc::Event::ResizeReady)).await;
            }
        });
        self.resize = Some(Pending {
            target,
            task,
            reply,
        });
        previous
    }
}
