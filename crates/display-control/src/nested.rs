//! Resize an explicitly owned nested desktop through its session launcher.
use crate::{
    DisplayCapabilities, DisplayController, DisplayMode, DisplayOutput, SessionTarget, command,
};
use anyhow::{Context, Result, ensure};
use futures_util::future::BoxFuture;
use std::{path::PathBuf, sync::Arc, time::Duration};

pub struct NestedDisplay {
    primary: Arc<dyn DisplayController>,
    target: SessionTarget,
    helper: PathBuf,
    operation: tokio::sync::Mutex<()>,
    environment: std::collections::BTreeMap<String, String>,
}

impl NestedDisplay {
    pub(crate) fn new(
        primary: Arc<dyn DisplayController>,
        target: SessionTarget,
        helper: PathBuf,
    ) -> Self {
        Self {
            primary,
            target,
            helper,
            operation: tokio::sync::Mutex::new(()),
            environment: std::collections::BTreeMap::new(),
        }
    }

    pub fn with_environment(
        primary: Arc<dyn DisplayController>,
        target: SessionTarget,
        helper: PathBuf,
        environment: std::collections::BTreeMap<String, String>,
    ) -> Self {
        Self {
            primary,
            target,
            helper,
            operation: tokio::sync::Mutex::new(()),
            environment,
        }
    }

    fn parent_kind(&self) -> Option<String> {
        const KEY: &str = "LIGHTOS_REMOTE_DESKTOP_RESIZE_PARENT_KIND";
        if self.environment.is_empty() {
            std::env::var(KEY).ok()
        } else {
            self.environment.get(KEY).cloned()
        }
    }

    async fn query(&self) -> Result<Vec<DisplayOutput>> {
        let primary = self.primary.clone();
        tokio::task::spawn_blocking(move || primary.outputs()).await?
    }

    async fn apply(&self, name: Option<&str>, mode: DisplayMode, fps: u32) -> Result<DisplayMode> {
        let _operation = self.operation.lock().await;
        mode.validate()?;
        let kind = self.parent_kind();
        let devkit = kind.as_deref() == Some("gnome-devkit-weston");
        ensure!(
            kind.as_deref() != Some("gnome-devkit"),
            "fixed GNOME devkit output"
        );
        ensure!(
            devkit || mode.scale == 1.0,
            "nested desktop resizing currently requires scale 1"
        );
        ensure!((1..=1_000).contains(&fps), "invalid refresh rate");
        ensure!(
            self.helper.is_absolute() && self.helper.is_file(),
            "nested display resize helper is unavailable"
        );
        let outputs = self.query().await?;
        ensure!(
            outputs.len() == 1,
            "nested resizing requires one owned output"
        );
        let selected = crate::select_output(&outputs, name)?;
        if crate::output_matches(selected, mode) {
            return Ok(mode);
        }
        let size_changed = (selected.width, selected.height) != (mode.width, mode.height);
        let selected = selected.name.clone();
        if size_changed {
            command::run_with_environment(
                &self.helper,
                &[
                    mode.width.to_string(),
                    mode.height.to_string(),
                    fps.to_string(),
                ],
                &self.target,
                &self.environment,
            )
            .await?;
        }
        loop {
            let current = self.query().await?;
            ensure!(current.len() == 1, "nested output layout changed");
            let active = crate::select_output(&current, Some(&selected))?;
            if crate::output_matches(active, mode) {
                return Ok(mode);
            }
            // Resizing the outer window changes the PipeWire stream first.
            // Wait for Mutter to advertise that exact mode before applying
            // scale. This keeps a 2x desktop at its original logical size.
            if devkit && (active.width, active.height) == (mode.width, mode.height) {
                // Mutter 50 advertises the new mode before its clients have
                // committed the resized surfaces. Applying 2x immediately can
                // leave a fullscreen window offset by half the screen. Only
                // settle a real outer resize. devkit_mode rechecks the output.
                if size_changed {
                    tokio::time::sleep(Duration::from_millis(180)).await;
                }
                let supported = crate::MutterDisplay::new(self.target.clone())
                    .devkit_mode(&selected, mode)
                    .await?;
                return self.primary.resize(Some(&selected), supported, fps).await;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    }
}

impl DisplayController for NestedDisplay {
    fn outputs(&self) -> Result<Vec<DisplayOutput>> {
        self.primary.outputs()
    }

    fn capabilities(&self) -> BoxFuture<'_, DisplayCapabilities> {
        Box::pin(async {
            let kind = self.parent_kind();
            if kind.as_deref() == Some("gnome-devkit") {
                return DisplayCapabilities::unavailable("fixed GNOME devkit output");
            }
            match tokio::time::timeout(Duration::from_secs(3), self.query()).await {
                Ok(Ok(outputs))
                    if outputs.len() == 1 && self.helper.is_absolute() && self.helper.is_file() =>
                {
                    if kind.as_deref() == Some("gnome-devkit-weston") {
                        return self.primary.capabilities().await;
                    }
                    DisplayCapabilities {
                        resize: true,
                        resize_scale: false,
                        reason: None,
                    }
                }
                _ => DisplayCapabilities::unavailable(
                    "owned nested output or resize helper is unavailable",
                ),
            }
        })
    }

    fn resize<'a>(
        &'a self,
        name: Option<&'a str>,
        mode: DisplayMode,
        fps: u32,
    ) -> BoxFuture<'a, Result<DisplayMode>> {
        Box::pin(async move {
            tokio::time::timeout(Duration::from_secs(5), self.apply(name, mode, fps))
                .await
                .context("nested desktop did not apply resolution before deadline")?
        })
    }
}
