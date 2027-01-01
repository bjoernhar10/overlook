//! Backend library for Overlook.

pub mod api;
pub mod apps;
pub mod autostart;
pub mod collect;
pub mod error;
pub mod flatpak;
mod history;
pub mod mock;
pub mod model;
mod proc_details;
mod systemd;

pub use api::procs::KillSignal;
pub use api::*;
pub use apps::AppMeta;
pub use collect::procs::ProcOptions;
pub use collect::{Collector, SysRoot};
pub use error::*;
pub use flatpak::is_flatpak;
pub use mock::*;
pub use model::*;
