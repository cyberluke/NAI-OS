use serde::{Deserialize, Serialize};
use std::fmt;

pub const LOCAL_NODE_ID: &str = "local";

/// Canonical identifier for a workstation or retro node on the NAF/1 bus.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct NodeId(pub String);

impl NodeId {
    #[must_use]
    pub fn local() -> Self {
        Self(LOCAL_NODE_ID.to_owned())
    }

    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn is_local(&self) -> bool {
        self.0 == LOCAL_NODE_ID || self.0 == "localhost"
    }
}

impl Default for NodeId {
    fn default() -> Self {
        Self::local()
    }
}

impl fmt::Display for NodeId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl AsRef<str> for NodeId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl From<String> for NodeId {
    fn from(value: String) -> Self {
        Self(value)
    }
}

impl From<&str> for NodeId {
    fn from(value: &str) -> Self {
        Self(value.to_owned())
    }
}

/// Operating-system family running on a NAF/1 node across the 1990-2027 hive.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OsFamily {
    Windows11,
    Windows10,
    WindowsXp,
    Windows2000,
    Windows98,
    LinuxXfce,
    LinuxSuse62,
    Wsl2,
    Os2Warp,
    FreeDos,
    HpUx,
    IbmAix,
    SunSolaris,
    Custom { name: String },
}

impl OsFamily {
    #[must_use]
    pub const fn is_retro(&self) -> bool {
        matches!(
            self,
            Self::WindowsXp
                | Self::Windows2000
                | Self::Windows98
                | Self::LinuxSuse62
                | Self::Os2Warp
                | Self::FreeDos
        )
    }

    #[must_use]
    pub const fn is_windows(&self) -> bool {
        matches!(
            self,
            Self::Windows11
                | Self::Windows10
                | Self::WindowsXp
                | Self::Windows2000
                | Self::Windows98
        )
    }

    #[must_use]
    pub const fn is_commercial_unix(&self) -> bool {
        matches!(self, Self::HpUx | Self::IbmAix | Self::SunSolaris)
    }

    #[must_use]
    pub const fn supports_full_gui(&self) -> bool {
        matches!(
            self,
            Self::Windows11 | Self::Windows10 | Self::LinuxXfce | Self::Wsl2
        )
    }
}

/// Functional role of a node within the NAI workstation fabric.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeRole {
    OperatorConsole,
    ComputeNode,
    SeatHost,
    RetroNode,
}

/// Advertised identity, platform, and capability descriptor for a connected node.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NodeDescriptor {
    pub id: NodeId,
    pub hostname: String,
    pub os_family: OsFamily,
    pub arch: String,
    pub role: NodeRole,
    #[serde(default)]
    pub capabilities: Vec<String>,
    pub online: bool,
    pub hlc_ms: u64,
}

/// Hybrid Logical Clock (HLC) stamp providing total causal ordering even when
/// retro nodes have dead or drifted CMOS batteries.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct HlcStamp {
    pub wall_ms: u64,
    pub logical: u32,
    pub node_id: String,
}

impl HlcStamp {
    #[must_use]
    pub fn new(wall_ms: u64, logical: u32, node_id: impl Into<String>) -> Self {
        Self {
            wall_ms,
            logical,
            node_id: node_id.into(),
        }
    }

    /// Advances the local HLC stamp given an observed local wall clock and an
    /// optional remote stamp. Guarantees strict monotonic progression over both
    /// `self` and `remote` even if `observed_wall_ms` is zero or drifted backward.
    pub fn tick(&mut self, observed_wall_ms: u64, remote: Option<&HlcStamp>) -> HlcStamp {
        let prev_wall = self.wall_ms;
        let prev_logical = self.logical;

        let (mut next_wall, mut next_logical) = match remote {
            Some(r) => {
                let max_wall = observed_wall_ms.max(prev_wall).max(r.wall_ms);
                let logical = if max_wall == prev_wall && max_wall == r.wall_ms {
                    prev_logical.max(r.logical).saturating_add(1)
                } else if max_wall == prev_wall {
                    prev_logical.saturating_add(1)
                } else if max_wall == r.wall_ms {
                    r.logical.saturating_add(1)
                } else {
                    0
                };
                (max_wall, logical)
            }
            None => {
                let max_wall = observed_wall_ms.max(prev_wall);
                let logical = if max_wall == prev_wall {
                    prev_logical.saturating_add(1)
                } else {
                    0
                };
                (max_wall, logical)
            }
        };

        // Guard against u32::MAX saturation so strict ordering always holds.
        let hit_saturation = match remote {
            Some(r) => {
                (next_wall == prev_wall && next_logical == prev_logical)
                    || (next_wall == r.wall_ms && next_logical == r.logical)
            }
            None => next_wall == prev_wall && next_logical == prev_logical,
        };
        if hit_saturation {
            next_wall = next_wall.saturating_add(1);
            next_logical = 0;
        }

        self.wall_ms = next_wall;
        self.logical = next_logical;
        self.clone()
    }
}
