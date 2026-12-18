//! Debounced index queue writing generated metadata into the repository
//! as stored files (plan F0.4).
//!
//! - [`queue`]: per repository and scope, one recalculation in flight, 1.5 s
//!   after the last change; dirty scopes survive a restart.
//! - [`store`]: write and prune generated files as real repository items,
//!   marked `compat.generated=true`.
//! - [`props`]: package properties (`deb.*`, `chart.*`, ...) in the compat
//!   property store.

pub mod props;
pub mod queue;
pub mod store;
