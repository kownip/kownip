//! kownip's settings: [`Config`], the loader that reads it from KOWNIP_*
//! environment variables, and the list of every setting. Only the top crate
//! depends on it, so that adding or editing a setting rebuilds little. What a
//! setting is, and the values the other crates name, are in
//! `moss_platform::config`.
#![deny(unsafe_code)]

mod load;
mod registry;

pub use load::*;
pub use registry::{
    apply_stored, config_value, lookup_setting, resolve, secret_value, settings, Registry,
};
