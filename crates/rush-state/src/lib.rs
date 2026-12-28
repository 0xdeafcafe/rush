//! What rush remembers itself, never inside a Claude config folder, so
//! Claude Code updates cannot clobber it and it cannot corrupt Claude Code:
//! config.json and state.json under rush's folder, the cost cache, the
//! vault of sign-ins, the roster of running views, what every rush process
//! knows together about each provider's health, and editing an agent's
//! JSON settings in place.
//!
//! Every file is read and written as Go rush does, byte for byte, so the
//! two can be switched between at any point (tests/fixtures are files Go
//! wrote, at go-final).
//!
//! Ported from internal/state, internal/instances, internal/health and
//! internal/settingsfile; agents and failure hold the parts of
//! internal/agent they need until that's ported.

pub mod agents;
pub mod config;
pub mod costcache;
pub mod dir;
pub mod envconfig;
pub use rush_core::failure;
pub mod health;
pub mod instances;
pub mod json;
pub mod lastview;
pub mod nudged;
pub mod profiles;
pub mod ranversion;
pub mod scratch;
pub mod settingsfile;
pub mod setup;
pub mod store;
pub mod time;
pub mod took;
pub mod vault;
pub mod writebehind;

pub use config::{Config, Disk, Dispatch, Emeritus, Folder, Login, Rest, SignIn, Start};
pub use costcache::CostCache;
pub use dir::{
    cache_dir, cache_path, dir, expand_home, key, set_thread_cache_dir, set_thread_dir,
    set_thread_dirs, thread_dirs,
};
pub use envconfig::{env_bool, env_name};
pub use profiles::{LOGINS_KIND, Pick, Profile, Room, Seat, ids};
pub use scratch::{
    MountFacts, VOLUME_MOUNT, VOLUME_NAME, make_scratch_root, mount_facts, old_scratch_root,
    pick_scratch_root, ready_volume_root, scratch_root, scratch_root_of, scratch_roots,
    set_thread_system_tmp, set_thread_volume, system_tmp, volume_mount, volume_ready, volume_root,
};
pub use store::{
    Overlay, Store, config_on_disk, forget_config, keep_before, set_on_save, write_bytes,
    write_json,
};
pub use time::Time;
pub use vault::{Keys, api_key, put_api_key, vault};
pub use writebehind::{flush, write_behind};

// Every test runs in a throwaway home (rush-testenv).
#[cfg(test)]
rush_testenv::sandboxed!();
