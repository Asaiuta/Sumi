//! First-party node transport. The desktop host owns credentials and authorization.
mod node;
mod protocol;

pub use node::run_node;
pub use protocol::{
    FRAME_LIMIT, Grants, HostMessage, NodeMessage, Phase, Setup, read_frame, validate_endpoint,
    validate_key, validate_names, write_frame,
};

pub const NODE_ARG: &str = "--sumi-vcp-node-v1";
pub const DEFAULT_TOOL: &str = "SumiMusicController";
