pub const CHANNEL: &str = "next";
pub const PROTOCOL_MAJOR: u32 = 1;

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
            channel: "stable".to_owned(),
        };
        assert!(!wrong_channel.is_compatible());
    }

    #[test]
    fn prost_round_trip_preserves_host_info_and_thread_messages() {
        let info = HostInfo {
            version: Some(ProtocolVersion::current()),
            host_id: "host-123".to_owned(),
            checkout_strategy: "cow_clone".to_owned(),
        };
        let bytes = info.encode_to_vec();
        let decoded = HostInfo::decode(&bytes[..]).unwrap();
        assert_eq!(decoded.host_id, "host-123");
        assert_eq!(decoded.checkout_strategy, "cow_clone");
        assert!(decoded.version.as_ref().unwrap().is_compatible());

        let event = v1::EventEnvelope {
            seq: 42,
            scope: "thread:main".to_owned(),
            kind: "run_updated".to_owned(),
            payload_json: "{\"status\":\"running\"}".to_owned(),
            resnapshot_required: false,
        };
        let decoded_event = v1::EventEnvelope::decode(&event.encode_to_vec()[..]).unwrap();
        assert_eq!(decoded_event.seq, 42);
        assert_eq!(decoded_event.scope, "thread:main");
    }
}
