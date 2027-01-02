pub use clap::Parser;
use clap::{Subcommand, ValueEnum};
use std::path::PathBuf;

/// Send files between your devices.
#[derive(Parser)]
#[command(name = "selo", version)]
pub struct Args {
    /// Write machine-readable results for automation
    #[arg(long, global = true)]
    pub json: bool,
    #[command(subcommand)]
    pub command: Command,
}

#[derive(Subcommand)]
pub enum Command {
    /// Send files and folders
    Send {
        #[command(flatten)]
        to: Targets,
        /// Return at once and deliver in the background
        #[arg(short, long)]
        background: bool,
        #[arg(required = true)]
        files: Vec<PathBuf>,
    },
    /// Send text or a link; reads standard input when none is given
    Text {
        #[command(flatten)]
        to: Targets,
        /// Queue without waiting for delivery
        #[arg(short, long)]
        background: bool,
        text: Option<String>,
    },
    /// Copy text to the clipboard of your devices, or print the last shared one
    Clip {
        /// Name of a device, instead of all of them; can be repeated
        #[arg(short, long)]
        device: Vec<String>,
        /// Copy to all devices that accept clipboard text (the default)
        #[arg(long, conflicts_with = "device")]
        all: bool,
        text: Option<String>,
    },
    /// Show or change settings for this device
    Config {
        /// Configure what this computer shares with a specific device
        #[arg(short, long)]
        device: Option<String>,
        /// Use an HTTPS iroh relay address or "default" for the public relays
        #[arg(long, conflicts_with = "device")]
        relay: Option<String>,
        /// Name shown to your other devices
        #[arg(long)]
        name: Option<String>,
        /// Sync copied text
        #[arg(long)]
        clipboard: Option<Switch>,
        /// Show notifications from paired phones
        #[arg(long)]
        notifications: Option<Switch>,
        /// Show incoming calls from paired phones
        #[arg(long)]
        calls: Option<Switch>,
        /// Show what plays on your devices and control it from each of them
        #[arg(long)]
        media: Option<Switch>,
        /// Mute this computer while a paired phone rings
        #[arg(long)]
        #[cfg(target_os = "linux")]
        mute_on_call: Option<Switch>,
    },
    /// List or change the apps whose notifications appear on this computer
    Notifications {
        /// Device sending the notifications
        #[arg(short, long)]
        device: Option<String>,
        /// App identifier from the list
        #[arg(long, requires = "state", conflicts_with = "all")]
        app: Option<String>,
        /// Change all apps, including new ones
        #[arg(long, requires = "state")]
        all: bool,
        /// Allow or block notifications
        state: Option<Switch>,
    },
    /// Show a QR code and link to receive one transfer without pairing
    Receive,
    /// Send files or text to a one-time transfer link
    SendOnce {
        link: String,
        #[arg(short, long)]
        background: bool,
        #[arg(conflicts_with = "text")]
        files: Vec<PathBuf>,
        /// Send text, or pipe it on standard input if no files are given
        #[arg(long)]
        text: Option<String>,
    },
    /// Make a phone ring loudly until you find it, even if it is on silent
    Ring { device: String },
    /// List paired devices
    Devices,
    /// List transfers, including queued sends
    Transfers,
    /// Cancel a transfer by ID
    Cancel { id: String },
    /// Show a code for another device, or pair with the link it shows
    Pair { link: Option<String> },
    /// Forget a device
    Unpair { device: String },
    /// Remove this device from all your devices
    Leave {
        /// Leave even if no other device can be told
        #[arg(long)]
        anyway: bool,
    },
    /// Manage the Selo background service
    #[cfg(target_os = "linux")]
    Service {
        #[command(subcommand)]
        action: Action,
    },
    /// Run the background service (normally started for you)
    #[cfg(target_os = "linux")]
    Daemon,
}

#[derive(clap::Args)]
pub struct Targets {
    /// Name of a device; not needed when only one is paired, can be repeated
    #[arg(short, long)]
    pub device: Vec<String>,
    /// Send to all paired devices that accept this content
    #[arg(long, conflicts_with = "device")]
    pub all: bool,
}

#[derive(Clone, Copy, PartialEq, ValueEnum)]
pub enum Switch {
    On,
    Off,
}

#[cfg(target_os = "linux")]
#[derive(Subcommand)]
pub enum Action {
    /// Enable and start the background service
    Enable,
    /// Stop and disable the background service
    Disable,
    /// Show whether the background service is enabled and running
    Status,
    #[command(hide = true)]
    Control,
    /// Set up and start the background service unless the user disabled it
    #[command(hide = true)]
    Setup {
        #[arg(long)]
        quiet: bool,
    },
    /// Stop and disable the background service without changing user preference
    #[command(hide = true)]
    Teardown {
        #[arg(long)]
        quiet: bool,
    },
}
