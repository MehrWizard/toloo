use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use toloo_lib::types::{LocalNode, LocalRoom};

/// Relay configuration handed to the Android `:relay` service process. It
/// carries the node and room keys so the service can keep hosting after the UI
/// process is gone; it is only ever persisted by the service through Android
/// Keystore-backed encryption.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayHostConfig {
    pub data_dir: String,
    pub node: LocalNode,
    pub rooms: HashMap<String, LocalRoom>,
    pub port: u16,
    pub proto: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use toloo_lib::types::Keypair;

    #[test]
    fn round_trips_service_config() {
        let node = LocalNode {
            sig: Keypair {
                pub_key: "sig-pub".to_owned(),
                priv_key: "sig-priv".to_owned(),
            },
            enc: Keypair {
                pub_key: "enc-pub".to_owned(),
                priv_key: "enc-priv".to_owned(),
            },
        };
        let mut rooms = HashMap::new();
        rooms.insert(
            "room".to_owned(),
            LocalRoom {
                sig: Keypair {
                    pub_key: "room-pub".to_owned(),
                    priv_key: "room-priv".to_owned(),
                },
            },
        );
        let config = RelayHostConfig {
            data_dir: "/data/user/0/com.irandawn.toloo/files".to_owned(),
            node,
            rooms,
            port: 17701,
            proto: "ws".to_owned(),
        };
        let json = serde_json::to_string(&config).unwrap();
        let parsed: RelayHostConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed.data_dir, config.data_dir);
        assert_eq!(parsed.node, config.node);
        assert_eq!(parsed.rooms, config.rooms);
        assert_eq!(parsed.port, 17701);
        assert_eq!(parsed.proto, "ws");
    }
}
