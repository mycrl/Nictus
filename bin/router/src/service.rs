use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use nictus::gateway::{
    self, GatewayFault, Node, NodeEvent, NodeOfflineReason, RTCIceServer, Session, SessionInfo,
    SessionParams, Snapshot, VideoCapabilities, server::NodeTransport,
};

use parking_lot::RwLock;
use tokio::sync::mpsc::UnboundedSender;
use uuid::Uuid;

struct NodeEntry {
    name: String,
    capabilities: VideoCapabilities,
    last_seen: Instant,
    snapshot: Option<Vec<u8>>,
    snapshot_revision: u64,
    transport: Option<NodeTransport>,
}

struct BrowserEntry {
    output: UnboundedSender<NodeEvent>,
}

#[derive(Default)]
struct Registry {
    nodes: HashMap<String, NodeEntry>,
    browsers: HashMap<u64, BrowserEntry>,
    sessions: HashMap<String, Session>,
}

/// In-memory gateway and streaming backend.
pub struct Service {
    registry: Arc<RwLock<Registry>>,
    ice_servers: Arc<[RTCIceServer]>,
    node_timeout: Duration,
}

impl Service {
    /// Creates an empty backend.
    pub fn new(ice_servers: Vec<RTCIceServer>, node_timeout: Duration) -> Self {
        Self {
            registry: Arc::new(RwLock::new(Registry::default())),
            ice_servers: ice_servers.into(),
            node_timeout,
        }
    }

    fn public_node(id: &str, node: &NodeEntry) -> Node {
        Node {
            id: id.to_owned(),
            name: node.name.clone(),
            capabilities: node.capabilities.clone(),
        }
    }

    fn broadcast(&self, event: NodeEvent) {
        let registry = self.registry.read();
        for browser in registry.browsers.values() {
            let _ = browser.output.send(event.clone());
        }
    }
}

#[gateway::async_trait]
impl gateway::server::Service for Service {
    async fn register(
        &self,
        name: String,
        capabilities: VideoCapabilities,
    ) -> Result<String, GatewayFault> {
        if name.trim().is_empty() {
            return Err(GatewayFault::new("node name must not be empty"));
        }

        if capabilities.codecs.is_empty() {
            return Err(GatewayFault::new("at least one encoder codec is required"));
        }

        if capabilities.resolutions.is_empty() {
            return Err(GatewayFault::new(
                "at least one output resolution is required",
            ));
        }

        if capabilities.frame_rates.is_empty() {
            return Err(GatewayFault::new("at least one frame rate is required"));
        }

        let node_id = Uuid::new_v4().to_string();
        self.registry.write().nodes.insert(
            node_id.clone(),
            NodeEntry {
                name,
                capabilities,
                last_seen: Instant::now(),
                snapshot: None,
                snapshot_revision: 0,
                transport: None,
            },
        );

        Ok(node_id)
    }

    async fn send_heartbeat(&self, node: String) -> Result<(), GatewayFault> {
        let mut registry = self.registry.write();
        let entry = registry
            .nodes
            .get_mut(&node)
            .ok_or_else(|| GatewayFault::new("node not found"))?;

        entry.last_seen = Instant::now();

        Ok(())
    }

    /// Returns the latest cached preview for one node.
    async fn get_snapshot(&self, node: &str) -> Option<Snapshot> {
        self.registry.read().nodes.get(node).and_then(|node| {
            node.snapshot.as_ref().map(|jpeg| Snapshot {
                jpeg: jpeg.clone(),
                revision: node.snapshot_revision,
            })
        })
    }

    /// Stores one uploaded preview and returns its new revision.
    async fn set_snapshot(&self, node: &str, jpeg: Vec<u8>) -> Option<u64> {
        let revision = {
            let mut registry = self.registry.write();
            let entry = registry.nodes.get_mut(node)?;
            entry.last_seen = Instant::now();
            entry.snapshot = Some(jpeg);
            entry.snapshot_revision += 1;
            entry.snapshot_revision
        };

        self.broadcast(NodeEvent::SnapshotUpdated {
            node: node.to_owned(),
            revision,
        });

        Some(revision)
    }

    async fn list_nodes(&self) -> Result<Vec<Node>, GatewayFault> {
        let registry = self.registry.read();
        let mut nodes = registry
            .nodes
            .iter()
            .filter(|(_, node)| node.transport.is_some())
            .map(|(id, node)| Self::public_node(id, node))
            .collect::<Vec<_>>();

        nodes.sort_by(|left, right| left.name.cmp(&right.name));

        Ok(nodes)
    }

    async fn list_sessions(&self) -> Result<Vec<SessionInfo>, GatewayFault> {
        let registry = self.registry.read();
        let mut sessions = registry
            .sessions
            .values()
            .map(SessionInfo::from)
            .collect::<Vec<_>>();

        sessions.sort_by(|left, right| left.id.cmp(&right.id));

        Ok(sessions)
    }

    async fn attach_node(
        &self,
        node: String,
        transport: NodeTransport,
    ) -> Result<(), GatewayFault> {
        let public = {
            let mut registry = self.registry.write();
            let entry = registry
                .nodes
                .get_mut(&node)
                .ok_or_else(|| GatewayFault::new("node not found"))?;

            entry.transport = Some(transport);

            Self::public_node(&node, entry)
        };

        self.broadcast(NodeEvent::NodeOnline { node: public });

        Ok(())
    }

    async fn detach_node(&self, node: &str) {
        let node_removed = {
            let mut registry = self.registry.write();
            let node_removed = registry.nodes.remove(node).is_some();
            registry.sessions.retain(|_, session| session.node != node);

            node_removed
        };

        if node_removed {
            self.broadcast(NodeEvent::NodeOffline {
                node: node.to_owned(),
                reason: NodeOfflineReason::Disconnected,
            });
        }
    }

    async fn attach_browser(
        &self,
        id: u64,
        output: UnboundedSender<NodeEvent>,
    ) -> Result<(), GatewayFault> {
        self.registry
            .write()
            .browsers
            .insert(id, BrowserEntry { output });

        Ok(())
    }

    async fn detach_browser(&self, id: u64) {
        self.registry.write().browsers.remove(&id);
    }

    async fn open_session(
        &self,
        params: SessionParams,
    ) -> Result<(Session, NodeTransport), GatewayFault> {
        {
            if params.settings.fps == 0 {
                return Err(GatewayFault::new("frame rate must be greater than zero"));
            }

            if params.settings.bitrate_kbps == 0 {
                return Err(GatewayFault::new("bitrate must be greater than zero"));
            }

            if params.settings.resolution.width == 0 || params.settings.resolution.height == 0 {
                return Err(GatewayFault::new("resolution must be greater than zero"));
            }
        }

        let mut registry = self.registry.write();
        let node = registry
            .nodes
            .get(&params.node)
            .ok_or_else(|| GatewayFault::new("node not found"))?;

        let transport = node
            .transport
            .clone()
            .ok_or_else(|| GatewayFault::new("node transport is not attached"))?;

        if registry
            .sessions
            .values()
            .any(|session| session.node == params.node)
        {
            return Err(GatewayFault::new("node already has an active session"));
        }

        if !node.capabilities.codecs.contains(&params.settings.codec) {
            return Err(GatewayFault::new("codec is not supported by this node"));
        }

        if !node
            .capabilities
            .resolutions
            .contains(&params.settings.resolution)
        {
            return Err(GatewayFault::new(
                "resolution is not supported by this node",
            ));
        }

        if !node.capabilities.frame_rates.contains(&params.settings.fps) {
            return Err(GatewayFault::new(
                "frame rate is not supported by this node",
            ));
        }

        let session = Session {
            id: Uuid::new_v4().to_string(),
            node: params.node.clone(),
            settings: params.settings,
            ice_servers: self.ice_servers.to_vec(),
        };

        registry
            .sessions
            .insert(session.id.clone(), session.clone());

        Ok((session, transport))
    }

    async fn session_finished(&self, session: &str) {
        self.registry.write().sessions.remove(session);
    }

    fn maintain(&self) {
        let expired = {
            let mut registry = self.registry.write();
            let expired = registry
                .nodes
                .iter()
                .filter(|(_, node)| node.last_seen.elapsed() >= self.node_timeout)
                .map(|(id, _)| id.clone())
                .collect::<Vec<_>>();

            for id in &expired {
                registry.nodes.remove(id);
            }

            registry
                .sessions
                .retain(|_, session| !expired.contains(&session.node));

            expired
        };

        for node in expired {
            self.broadcast(NodeEvent::NodeOffline {
                node,
                reason: NodeOfflineReason::HeartbeatTimeout,
            });
        }
    }
}
