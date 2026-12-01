use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use image::{
    ExtendedColorType, RgbImage,
    codecs::jpeg::JpegEncoder,
    imageops::{self, FilterType},
};

use nictus::{
    capture::{MonitorInfo, list_monitors, snapshot as capture_snapshot},
    gateway::node::NodeClient,
};

use tokio::task::spawn_blocking;

use crate::config::Config;

const PREVIEW_MAX_WIDTH: u32 = 480;
const PREVIEW_MAX_HEIGHT: u32 = 300;
const PREVIEW_JPEG_QUALITY: u8 = 80;

pub struct Monitor;

impl Monitor {
    /// Periodically captures and uploads one browser preview.
    pub async fn run(client: NodeClient, config: Arc<Config>) {
        let interval = Duration::from_secs(config.snapshot.interval.max(1));

        loop {
            let capture_started = Instant::now();
            match Self::snapshot(config.clone()).await {
                Ok(jpeg) => {
                    let capture_ms = capture_started.elapsed().as_secs_f64() * 1000.0;
                    let bytes = jpeg.len();
                    let upload_started = Instant::now();

                    if let Err(error) = client.upload_snapshot(jpeg).await {
                        tracing::warn!(
                            %error,
                            capture_ms,
                            upload_ms = upload_started.elapsed().as_secs_f64() * 1000.0,
                            bytes,
                            "snapshot upload failed"
                        );
                    } else {
                        tracing::debug!(
                            capture_ms,
                            upload_ms = upload_started.elapsed().as_secs_f64() * 1000.0,
                            bytes,
                            "snapshot uploaded"
                        );
                    }
                }
                Err(error) => tracing::warn!(
                    %error,
                    capture_ms = capture_started.elapsed().as_secs_f64() * 1000.0,
                    "snapshot capture failed"
                ),
            }

            tokio::time::sleep(interval).await;
        }
    }

    pub fn find(wanted: Option<&str>) -> Result<MonitorInfo> {
        let monitors = list_monitors().context("failed to enumerate displays")?;

        if let Some(wanted) = wanted
            && !monitors
                .iter()
                .any(|monitor| monitor.device_name == wanted || monitor.name == wanted)
        {
            tracing::warn!(%wanted, "configured monitor is unavailable; using a fallback");
        }

        wanted
            .and_then(|wanted| {
                monitors
                    .iter()
                    .find(|monitor| monitor.device_name == wanted || monitor.name == wanted)
            })
            .or_else(|| monitors.iter().find(|monitor| monitor.primary))
            .or_else(|| monitors.first())
            .cloned()
            .context("no active display is available")
    }

    pub async fn snapshot(config: Arc<Config>) -> Result<Vec<u8>> {
        spawn_blocking(move || {
            let monitor = Self::find(config.capture.monitor.as_deref())?;

            let image = capture_snapshot(monitor.id)
                .with_context(|| format!("failed to snapshot {}", monitor.name))?;
            let pixels = image
                .pixels_bgra
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|pixel| [pixel[2], pixel[1], pixel[0]])
                .collect::<Vec<u8>>();
            let image = RgbImage::from_raw(image.width, image.height, pixels)
                .context("failed to create snapshot RGB image")?;
            let (width, height) = preview_dimensions(image.width(), image.height());
            let preview = if width != image.width() || height != image.height() {
                imageops::resize(&image, width, height, FilterType::Triangle)
            } else {
                image
            };

            let mut jpeg = Vec::new();

            JpegEncoder::new_with_quality(&mut jpeg, PREVIEW_JPEG_QUALITY)
                .encode(
                    preview.as_raw(),
                    preview.width(),
                    preview.height(),
                    ExtendedColorType::Rgb8,
                )
                .context("failed to encode snapshot as JPEG")?;

            Ok(jpeg)
        })
        .await?
    }
}

fn preview_dimensions(width: u32, height: u32) -> (u32, u32) {
    let scale = (f64::from(PREVIEW_MAX_WIDTH) / f64::from(width))
        .min(f64::from(PREVIEW_MAX_HEIGHT) / f64::from(height))
        .min(1.0);

    (
        ((f64::from(width) * scale).round() as u32).max(1),
        ((f64::from(height) * scale).round() as u32).max(1),
    )
}
