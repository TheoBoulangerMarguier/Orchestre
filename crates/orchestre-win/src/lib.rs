//! OS helpers used by the core.
//!
//! On Windows these call Win32. On Linux they are a stand-in so the core can be
//! tested; that stand-in is not a security boundary.

mod confine;
mod creds;
mod daemon;
mod dirs;
mod fs;
pub mod job;
mod lock;
mod names;
mod pipe;
pub mod spawn;

pub use confine::{process_in_appcontainer, run_fetch_helper};
pub use creds::{
    CredentialStore, FileCredentialStore, api_key_target, default_store, test_api_key_target,
};
pub use daemon::spawn_detached;
pub use dirs::{Homes, default_homes};
pub use fs::{
    FileIdentity, OpenKind, Opened, PathError, identity, is_reparse_point, open_nofollow,
    open_readwrite_exclusive, path_is_within,
};
pub use job::{Job, JobError, ProcessProbe};
pub use lock::{FileLock, LockError, try_lock_exclusive};
pub use names::{is_reserved_device, name_has_forbidden_chars, name_trailing_dot_or_space};
pub use pipe::{PipeServer, PipeStream, listen_pipe, pipe_name, pipe_ready, serve_pipe};
pub use spawn::{SpawnError, SpawnOutput, SpawnRequest, child_env, run_child};

/// True when this build uses the real Windows checks.
pub const IS_WINDOWS: bool = cfg!(windows);
