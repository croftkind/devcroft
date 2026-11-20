use nsh_core::prelude::*;

/// Connection details reported by the local preview host.
#[derive(JsObject)]
pub struct Connection {
    pub host_id: String,
    pub channel: String,
    pub protocol_major: u32,
}

/// Connects the desktop to the local preview host.
#[module]
pub struct PreviewHost;

#[module]
impl PreviewHost {
    /// Reports the running host's identity, starting the matching helper if needed.
    pub async fn connect() -> Result<Connection, String> {
        blocking(|| {
            let info =
                devcroft_next_client::connect_or_start().map_err(|error| format!("{error:#}"))?;
            Ok(Connection {
                host_id: info.host_id,
                channel: info.version.channel,
                protocol_major: info.version.protocol_major,
            })
        })
        .await
        .map_err(|error| format!("connection worker: {error}"))?
    }
}

#[native_module("devcroft-next/native")]
fn native(registry: &mut Registry) {
    registry.module::<PreviewHost>();
}
