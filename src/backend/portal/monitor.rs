use super::*;
use display_control::DisplayOutput;

pub(super) struct Monitor {
    pub node: u32,
    pub logical: (u32, u32),
    pub output: DisplayOutput,
    pub mapping: Option<String>,
}

// Keep the old capture live until the compositor has provided an actual frame
// from the requested node. Candidate buffers never reach the current viewer.
pub(super) struct Capture {
    pub frames: watch::Receiver<Option<Arc<Frame>>>,
    pub cursors: watch::Receiver<Option<Arc<CursorFrame>>>,
    pub failure: watch::Receiver<Option<String>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    source: watch::Sender<Option<Arc<Frame>>>,
}
impl Drop for Capture {
    fn drop(&mut self) {
        stop_capture_worker(&self.stop, &mut self.worker, &self.source);
    }
}
impl Capture {
    pub async fn open(
        cast: &Screencast,
        session: &Session<RemoteDesktop>,
        node: u32,
    ) -> Result<Self> {
        let fd = timeout(
            CALL_TIMEOUT,
            cast.open_pipe_wire_remote(session, OpenPipeWireRemoteOptions::default()),
        )
        .await??;
        let (source, frames) = watch::channel(None);
        let (cursor, cursors) = watch::channel(None);
        let (failed, failure) = watch::channel(None);
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = stop.clone();
        let video = source.clone();
        let worker = thread::Builder::new()
            .name("portal-pipewire".into())
            .spawn(move || {
                let result =
                    capture_pipewire(fd, node, video, cursor, failed.clone(), worker_stop.clone());
                if !worker_stop.load(Ordering::Acquire) && failed.borrow().is_none() {
                    failed.send_replace(Some(
                        result
                            .err()
                            .map(|e| e.to_string())
                            .unwrap_or_else(|| "PipeWire stopped".into()),
                    ));
                }
            })?;
        let mut capture = Self {
            frames,
            cursors,
            failure,
            stop,
            worker: Some(worker),
            source,
        };
        timeout(FIRST_FRAME_TIMEOUT, async {
            loop {
                if let Some(reason) = capture.failure.borrow().as_ref() {
                    bail!("{reason}");
                }
                if capture.frames.borrow().is_some() {
                    return Ok::<(), anyhow::Error>(());
                }
                tokio::select! {
                    changed=capture.frames.changed()=>changed.context("PipeWire video ended")?,
                    changed=capture.failure.changed()=>changed.context("PipeWire status ended")?,
                }
            }
        })
        .await
        .context("Portal produced no initial video frame")??;
        Ok(capture)
    }
    pub fn publish(
        &mut self,
        monitor: &mut Monitor,
        frames: &watch::Sender<Option<Arc<Frame>>>,
        cursors: &watch::Sender<Option<Arc<CursorFrame>>>,
    ) {
        let first = self.frames.borrow_and_update().clone();
        if let Some(frame) = &first {
            monitor.output.width = frame.width;
            monitor.output.height = frame.height;
            monitor.output.scale = f64::from(frame.width) / f64::from(monitor.logical.0);
        }
        cursors.send_replace(self.cursors.borrow_and_update().clone());
        frames.send_replace(first);
    }
}
