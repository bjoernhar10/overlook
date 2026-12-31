//! Backend des Linux Task Managers.

pub mod api;
pub mod apps;
pub mod collect;
pub mod error;
pub mod mock;
pub mod model;
mod systemd;

pub use api::procs::KillSignal;
pub use api::*;
pub use apps::AppMeta;
pub use collect::procs::ProcOptions;
pub use collect::{Collector, SysRoot};
pub use error::*;
pub use mock::*;
pub use model::*;
