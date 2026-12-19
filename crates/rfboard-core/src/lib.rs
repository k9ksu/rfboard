//! RFBOARD core: a 1980s-style bulletin board over HF radio, with Data2G ARQ as the
//! phone line. No UI or OS code, so it is testable and reusable. PROTOCOL.md is the
//! on-air spec.

pub mod bits;
pub mod call;
pub mod compress;
pub mod proto;
pub mod schema;
pub mod text;
pub mod totp;

/// Version shown in the app, bumped with every build.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const COMMIT: &str = env!("RFBOARD_COMMIT");
pub const BUILD_DATE: &str = env!("RFBOARD_BUILD_DATE");
pub mod bbs;
pub mod eval;
pub mod link;
pub mod sim;
pub mod store;
pub mod user;
