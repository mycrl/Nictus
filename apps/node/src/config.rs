use std::{fs, path::Path, sync::Arc};

use anyhow::{Context, Result, bail};
use nictus::{
    codec::{
        VideoCodec as VideoCodecImplementation, VideoCodecCatalog, VideoCodecId, VideoCodecType,
    },
    gateway::VideoCodec,
    hal::Graphics,
    streaming::VideoResolution,
};

use serde::Deserialize;
use url::Url;

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Server {
    /// Router base URL, for example `http://127.0.0.1:8080`.
    pub address: String,
    /// Name shown to browsers.
    pub name: String,
    /// Heartbeat interval in seconds.
    #[serde(default = "Server::default_heartbeat")]
    pub heartbeat_seconds: u64,
    /// Reconnect delay after the gateway connection fails.
    #[serde(default = "Server::default_reconnect")]
    pub reconnect_seconds: u64,
}

impl Server {
    /// Converts the router base URL into the node gateway WebSocket URL.
    pub fn websocket_url(&self) -> Result<String> {
        let mut url = Url::parse(self.address.trim())
            .context("server.address must be a valid HTTP or HTTPS URL")?;
        let scheme = match url.scheme() {
            "http" => "ws",
            "https" => "wss",
            value => bail!("server.address must use http or https, not {value}"),
        };

        url.set_scheme(scheme)
            .map_err(|_| anyhow::anyhow!("failed to derive WebSocket scheme"))?;
        url.set_path("/api/node/stream");
        url.set_query(None);
        url.set_fragment(None);

        Ok(url.to_string())
    }

    fn default_heartbeat() -> u64 {
        10
    }

    fn default_reconnect() -> u64 {
        3
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Capture {
    /// Monitor device name or friendly name used for streaming and snapshots.
    ///
    /// `None` uses the primary display. A configured display that is no longer
    /// available falls back to the primary display or the first active display.
    pub monitor: Option<String>,
    /// Whether Windows Graphics Capture includes the cursor.
    #[serde(default = "Capture::default_cursor")]
    pub cursor: bool,
    /// Whether Windows Graphics Capture draws its capture border.
    #[serde(default = "Capture::default_draw_border")]
    pub draw_border: bool,
    /// Output resolutions advertised to browsers.
    #[serde(default)]
    pub resolutions: Vec<VideoResolution>,
    /// Output frame rates advertised to browsers.
    #[serde(default)]
    pub frame_rates: Vec<u32>,
}

impl Capture {
    fn default_cursor() -> bool {
        true
    }

    fn default_draw_border() -> bool {
        true
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Snapshot {
    /// Whether the host uploads periodic browser previews.
    #[serde(default = "Snapshot::default_enable")]
    pub enabled: bool,
    /// Delay between screenshot uploads.
    #[serde(default = "Snapshot::default_interval")]
    pub interval: u64,
}

impl Snapshot {
    fn default_enable() -> bool {
        true
    }

    fn default_interval() -> u64 {
        60
    }
}

impl Default for Snapshot {
    fn default() -> Self {
        Self {
            enabled: Self::default_enable(),
            interval: Self::default_interval(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Audio {
    /// Enable WASAPI output-loopback capture.
    #[serde(default = "Audio::default_enable")]
    pub enabled: bool,
    /// Output device name used for loopback capture.
    ///
    /// `None` uses the Windows default output device. A configured device that
    /// is no longer available also falls back to the default.
    pub device: Option<String>,
}

impl Audio {
    fn default_enable() -> bool {
        true
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Input {
    /// Whether the browser may inject mouse and keyboard events.
    #[serde(default = "Input::default_enable")]
    pub enabled: bool,
}

impl Input {
    fn default_enable() -> bool {
        true
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Streaming {
    /// Number of candidates gathered before the offer is sent.
    #[serde(default = "Streaming::default_ice_candidate_pool_size")]
    pub ice_candidate_pool_size: u8,
    /// Video codecs advertised to browsers.
    #[serde(default = "Streaming::default_codecs")]
    pub codecs: Vec<VideoCodec>,
    /// Exact encoder implementation names selected per codec.
    #[serde(default)]
    pub encoders: Encoders,
}

impl Streaming {
    /// Returns whether `codec` may be advertised and selected.
    pub fn codec_enabled(&self, codec: VideoCodec) -> bool {
        self.codecs.contains(&codec)
    }

    /// Resolves the configured encoder for one codec.
    pub fn encoder(
        &self,
        codec: VideoCodec,
        graphics: &Arc<Graphics>,
    ) -> Result<Option<VideoCodecImplementation>> {
        if !self.codec_enabled(codec) {
            bail!("codec {codec:?} is disabled in streaming.codecs");
        }

        let Some(name) = self.encoder_name(codec) else {
            return Ok(None);
        };
        let codec_id = Self::codec_id(codec);

        VideoCodecCatalog::encoder_implementations(codec_id, graphics)
            .into_iter()
            .find(|implementation| {
                implementation.ty() == VideoCodecType::Encoder(codec_id)
                    && implementation.codec_name() == name
            })
            .map(Some)
            .ok_or_else(|| anyhow::anyhow!("unsupported encoder `{name}` for {codec:?}"))
    }

    pub(crate) fn validate(&self, graphics: &Arc<Graphics>) -> Result<()> {
        if self.codecs.is_empty() {
            bail!("streaming.codecs must not be empty");
        }

        for codec in &self.codecs {
            let id = Self::codec_id(*codec);
            let implementations = VideoCodecCatalog::encoder_implementations(id, graphics);
            if implementations.is_empty() {
                bail!("streaming.codecs contains unavailable codec {codec:?}");
            }

            if let Some(name) = self.encoder_name(*codec)
                && !implementations.iter().any(|implementation| {
                    implementation.ty() == VideoCodecType::Encoder(id)
                        && implementation.codec_name() == name
                })
            {
                let supported = implementations
                    .iter()
                    .map(|implementation| implementation.codec_name())
                    .collect::<Vec<_>>()
                    .join(", ");

                bail!(
                    "unsupported encoder `{name}` for {codec:?}; available encoders: {supported}"
                );
            }
        }

        for codec in [VideoCodec::H264, VideoCodec::Hevc, VideoCodec::Av1] {
            if self.encoder_name(codec).is_some() && !self.codec_enabled(codec) {
                bail!("streaming.encoders configures disabled codec {codec:?}");
            }
        }

        Ok(())
    }

    fn encoder_name(&self, codec: VideoCodec) -> Option<&str> {
        match codec {
            VideoCodec::H264 => self.encoders.h264.as_deref(),
            VideoCodec::Hevc => self.encoders.hevc.as_deref(),
            VideoCodec::Av1 => self.encoders.av1.as_deref(),
        }
    }

    fn codec_id(codec: VideoCodec) -> VideoCodecId {
        match codec {
            VideoCodec::H264 => VideoCodecId::AVC,
            VideoCodec::Hevc => VideoCodecId::HEVC,
            VideoCodec::Av1 => VideoCodecId::AV1,
        }
    }

    fn default_ice_candidate_pool_size() -> u8 {
        4
    }

    fn default_codecs() -> Vec<VideoCodec> {
        vec![VideoCodec::H264, VideoCodec::Hevc, VideoCodec::Av1]
    }
}

impl Default for Streaming {
    fn default() -> Self {
        Self {
            ice_candidate_pool_size: Self::default_ice_candidate_pool_size(),
            codecs: Self::default_codecs(),
            encoders: Encoders::default(),
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Encoders {
    /// Exact FFmpeg encoder name for H.264.
    pub h264: Option<String>,
    /// Exact FFmpeg encoder name for HEVC.
    pub hevc: Option<String>,
    /// Exact FFmpeg encoder name for AV1.
    pub av1: Option<String>,
}

/// Node runtime configuration.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub struct Config {
    /// Gateway router connection.
    pub server: Server,
    /// Screen capture settings.
    pub capture: Capture,
    /// Periodic browser snapshot settings.
    #[serde(default)]
    pub snapshot: Snapshot,
    /// System-audio loopback settings.
    pub audio: Audio,
    /// Browser mouse and keyboard injection.
    #[serde(default)]
    pub input: Input,
    /// WebRTC networking settings.
    #[serde(default)]
    pub streaming: Streaming,
}

impl Config {
    /// Loads and validates one TOML configuration file.
    pub fn load(path: impl AsRef<Path>) -> Result<Arc<Self>> {
        let config: Self = toml::from_str(&fs::read_to_string(path.as_ref())?)?;

        {
            if config.server.name.trim().is_empty() {
                bail!("server.name must not be empty");
            }

            config.server.websocket_url()?;

            if config.snapshot.enabled && config.snapshot.interval == 0 {
                bail!("snapshot.interval must be greater than zero");
            }

            if config.capture.resolutions.is_empty() {
                bail!("capture.resolutions must not be empty");
            }

            if config
                .capture
                .resolutions
                .iter()
                .any(|resolution| resolution.width == 0 || resolution.height == 0)
            {
                bail!("capture.resolutions must be greater than zero");
            }

            if config.capture.resolutions.iter().any(|resolution| {
                !resolution.width.is_multiple_of(2) || !resolution.height.is_multiple_of(2)
            }) {
                bail!("capture.resolutions must have even dimensions");
            }

            if config.capture.frame_rates.is_empty() {
                bail!("capture.frame-rates must not be empty");
            }

            if config
                .capture
                .frame_rates
                .iter()
                .any(|frame_rate| !(1..=1000).contains(frame_rate))
            {
                bail!("capture.frame-rates must be between 1 and 1000");
            }
        }

        Ok(config.into())
    }
}
