use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize, de::DeserializeOwned};

pub const CHANNEL: &str = "next";
pub const PROTOCOL_MAJOR: u32 = 1;
pub const FRAME_LIMIT: usize = 1024 * 1024;

#[derive(Debug, Deserialize, Serialize)]
pub struct Request {
    pub id: String,
    pub method: String,
    pub params: ProtocolVersion,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct ProtocolVersion {
    pub protocol_major: u32,
    pub channel: String,
}

impl Default for ProtocolVersion {
    fn default() -> Self {
        Self {
            protocol_major: PROTOCOL_MAJOR,
            channel: CHANNEL.to_owned(),
        }
    }
}

impl ProtocolVersion {
    pub fn is_compatible(&self) -> bool {
        self.protocol_major == PROTOCOL_MAJOR && self.channel == CHANNEL
    }
}

#[derive(Debug, Deserialize, Serialize)]
pub struct HostInfo {
    #[serde(flatten)]
    pub version: ProtocolVersion,
    pub host_id: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Reply {
    pub id: String,
    #[serde(flatten)]
    pub outcome: Outcome,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Result(HostInfo),
    Error(RpcError),
}

#[derive(Debug, Deserialize, Serialize)]
pub struct RpcError {
    pub code: String,
    pub message: String,
}

pub fn read_frame<T: DeserializeOwned>(mut reader: impl Read) -> io::Result<T> {
    let mut header = [0; 4];
    reader.read_exact(&mut header)?;
    let len = u32::from_be_bytes(header) as usize;
    if len == 0 || len > FRAME_LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "invalid IPC frame length",
        ));
    }
    let mut bytes = vec![0; len];
    reader.read_exact(&mut bytes)?;
    serde_json::from_slice(&bytes).map_err(io::Error::other)
}

pub fn write_frame(mut writer: impl Write, value: &impl Serialize) -> io::Result<()> {
    let bytes = serde_json::to_vec(value).map_err(io::Error::other)?;
    if bytes.len() > FRAME_LIMIT {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "IPC frame exceeds limit",
        ));
    }
    writer.write_all(&(bytes.len() as u32).to_be_bytes())?;
    writer.write_all(&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_truncation() {
        let reply = Reply {
            id: "a".to_owned(),
            outcome: Outcome::Result(HostInfo {
                version: ProtocolVersion::default(),
                host_id: "preview".to_owned(),
            }),
        };
        let mut buffer = Vec::new();
        write_frame(&mut buffer, &reply).unwrap();
        let decoded = read_frame::<Reply>(&buffer[..]).unwrap();
        assert_eq!(decoded.id, "a");
        assert!(matches!(decoded.outcome, Outcome::Result(info) if info.host_id == "preview"));
        buffer.pop();
        assert_eq!(
            read_frame::<Reply>(&buffer[..]).unwrap_err().kind(),
            io::ErrorKind::UnexpectedEof
        );
    }

    #[test]
    fn oversized_length_fails_before_payload_read() {
        let header = ((FRAME_LIMIT + 1) as u32).to_be_bytes();
        assert_eq!(
            read_frame::<Reply>(&header[..]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}
