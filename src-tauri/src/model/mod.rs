//! Types shared with the UI. `npm run bindings` exports each one to `src/bindings/<Type>.ts`.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

mod account;
mod settings;
mod presence;
mod launching;
mod bulk_servers;
mod app_info;
mod games;
mod records;

pub use account::*;
pub use settings::*;
pub use presence::*;
pub use launching::*;
pub use bulk_servers::*;
pub use app_info::*;
pub use games::*;
pub use records::*;
