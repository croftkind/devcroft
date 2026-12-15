use std::{env, path::PathBuf};

use prost::Message;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let proto_root = PathBuf::from(env::var("CARGO_MANIFEST_DIR")?).join("proto");
    let protos = [
        proto_root.join("devcroft/v1/host.proto"),
        proto_root.join("devcroft/v1/task.proto"),
        proto_root.join("devcroft/v1/thread.proto"),
        proto_root.join("devcroft/v1/workspace.proto"),
        proto_root.join("devcroft/v1/terminal.proto"),
        proto_root.join("devcroft/v1/content.proto"),
        proto_root.join("devcroft/v1/wiki.proto"),
    ];

    println!("cargo:rerun-if-changed={}", proto_root.display());
    for proto in &protos {
        println!("cargo:rerun-if-changed={}", proto.display());
    }

    let file_descriptors = protox::compile(&protos, [&proto_root])?;
    let encoded = file_descriptors.encode_to_vec();
    let decoded = prost_types::FileDescriptorSet::decode(&encoded[..])?;

    let mut config = tonic_prost_build::configure();
    for message in ["ProviderModelInfo", "ProviderEffortOption"] {
        config = config.type_attribute(
            format!(".devcroft.v1.{message}"),
            "#[derive(serde::Serialize, serde::Deserialize)]",
        );
    }
    for message in [
        "TaskProgress",
        "TaskSummary",
        "Subtask",
        "TaskComment",
        "TaskArtifactLink",
        "TaskPullRequestLink",
        "TaskSessionLink",
        "TaskDetail",
        "ListTasksResponse",
        "LinkSessionTaskResponse",
        "UnlinkSessionTaskResponse",
        "LinkTaskArtifactResponse",
        "UnlinkTaskArtifactResponse",
        "LinkTaskPullRequestResponse",
        "UnlinkTaskPullRequestResponse",
    ] {
        config = config.type_attribute(
            format!(".devcroft.v1.{message}"),
            "#[derive(serde::Serialize)]",
        );
    }
    config
        .build_server(true)
        .build_client(true)
        .compile_fds(decoded)?;

    Ok(())
}
