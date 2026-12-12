use clap::{ArgAction, Args};

/// Internal hidden subcommand executed inside a bubblewrap sandbox to bridge UDS sockets.
#[derive(Debug, Clone, Args)]
pub struct BwrapNetBridgeArgs {
    #[arg(long = "outbound", action = ArgAction::Append)]
    pub outbound: Vec<String>,
    #[arg(long = "inbound", action = ArgAction::Append)]
    pub inbound: Vec<String>,
    #[arg(last = true, required = true)]
    pub command: Vec<String>,
}
