use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use capture::{MonitorInfo, list_monitors, snapshot as capture_snapshot};
use image::{ExtendedColorType, codecs::jpeg::JpegEncoder};
use reqwest::{Client, Url, header::CONTENT_TYPE};
use tokio::task::spawn_blocking;

use crate::config::Config;

pub struct Monitor;

impl Monitor {
    /// Periodically captures and uploads one browser preview.
    pub async fn run(node_id: String, config: Arc<Config>) {
        let interval = Duration::from_secs(config.snapshot.interval.max(1));
        let uploader = match SnapshotUploader::new(&config.server.address, &node_id) {
            Ok(uploader) => uploader,
            Err(error) => {
                tracing::error!(%error, "snapshot uploader initialization failed");

                return;
            }
        };

        loop {
            let capture_started = Instant::now();
            match Self::snapshot(config.clone()).await {
                Ok(jpeg) => {
                    let capture_ms = capture_started.elapsed().as_secs_f64() * 1000.0;
                    let bytes = jpeg.len();
                    let upload_started = Instant::now();

                    if let Err(error) = uploader.upload(jpeg).await {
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

            let mut jpeg = Vec::new();

            JpegEncoder::new_with_quality(&mut jpeg, config.snapshot.quality)
                .encode(
                    &image
                        .pixels_bgra
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .flat_map(|pixel| [pixel[2], pixel[1], pixel[0]])
                        .collect::<Vec<u8>>(),
                    image.width,
                    image.height,
                    ExtendedColorType::Rgb8,
                )
                .context("failed to encode snapshot as JPEG")?;

            Ok(jpeg)
        })
        .await?
    }
}

struct SnapshotUploader {
    client: Client,
    url: Url,
}

impl SnapshotUploader {
    fn new(router_address: &str, node_id: &str) -> Result<Self> {
        let base = router_address.trim_end_matches('/');
        let url = Url::parse(&format!("{base}/api/nodes/{node_id}/snapshot"))
            .context("invalid server.address")?;

        Ok(Self {
            client: Client::new(),
            url,
        })
    }

    async fn upload(&self, jpeg: Vec<u8>) -> Result<()> {
        let response = self
            .client
            .post(self.url.clone())
            .header(CONTENT_TYPE, "image/jpeg")
            .body(jpeg)
            .send()
            .await
            .context("snapshot HTTP request failed")?;

        if !response.status().is_success() {
            bail!("snapshot upload returned HTTP {}", response.status());
        }

        Ok(())
    }
}
