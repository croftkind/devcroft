pub const CHANNEL: &str = "stable";
pub const PROTOCOL_MAJOR: u32 = 8;

/// Workspace IDs double as a single directory name in the host and desktop.
pub fn valid_workspace_id(id: &str) -> bool {
    !matches!(id, "" | "." | "..") && !id.contains(['/', '\\']) && !id.chars().any(char::is_control)
}

/// Publication limits shared by the daemon, desktop bridge and offline preview.
pub mod artifact_limits {
    pub const MAX_ASSETS: usize = 64;
    pub const MAX_FILE_BYTES: usize = 2 * 1024 * 1024;
    pub const MAX_TOTAL_ASSET_BYTES: usize = 24 * 1024 * 1024;
}

pub mod v1 {
    tonic::include_proto!("devcroft.v1");
}

pub use v1::{HostInfo, ProtocolVersion};

impl ProtocolVersion {
    pub fn current() -> Self {
        Self {
            protocol_major: PROTOCOL_MAJOR,
            channel: CHANNEL.to_owned(),
        }
    }

    pub fn is_compatible(&self) -> bool {
        self.protocol_major == PROTOCOL_MAJOR && self.channel == CHANNEL
    }
}

#[cfg(test)]
mod tests {
    use prost::Message;

    use super::*;

    #[test]
    fn protocol_version_compatibility_checks_major_and_channel() {
        let current = ProtocolVersion::current();
        assert!(current.is_compatible());

        let wrong_major = ProtocolVersion {
            protocol_major: PROTOCOL_MAJOR + 1,
            channel: CHANNEL.to_owned(),
        };
        assert!(!wrong_major.is_compatible());

        let wrong_channel = ProtocolVersion {
            protocol_major: PROTOCOL_MAJOR,
            channel: "foreign".to_owned(),
        };
        assert!(!wrong_channel.is_compatible());
    }

    #[test]
    fn prost_round_trip_preserves_host_info_and_events() {
        let info = HostInfo {
            version: Some(ProtocolVersion::current()),
            host_id: "host-123".to_owned(),
            checkout_strategy: "cow_clone".to_owned(),
            data_dir: "/tmp/devcroft-test".to_owned(),
            data_dir_overridden_by_env: true,
            host_binary_sha256: "deadbeef".to_owned(),
        };
        let bytes = info.encode_to_vec();
        let decoded = HostInfo::decode(&bytes[..]).unwrap();
        assert_eq!(decoded.host_id, "host-123");
        assert_eq!(decoded.checkout_strategy, "cow_clone");
        assert_eq!(decoded.data_dir, "/tmp/devcroft-test");
        assert!(decoded.data_dir_overridden_by_env);
        assert!(decoded.version.as_ref().unwrap().is_compatible());

        let event = v1::EventEnvelope {
            seq: 42,
            scope: "conversation:conv-1".to_owned(),
            kind: "attempt_updated".to_owned(),
            payload_json: "{\"status\":\"running\"}".to_owned(),
            resnapshot_required: false,
        };
        let decoded_event = v1::EventEnvelope::decode(&event.encode_to_vec()[..]).unwrap();
        assert_eq!(decoded_event.seq, 42);
        assert_eq!(decoded_event.scope, "conversation:conv-1");
    }
}
