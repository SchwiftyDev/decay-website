//! Authentication and authorization seams.
//!
//! @requirements F-04, F-05, F-06, F-07, F-12

pub mod authz;
pub mod csrf;
pub mod device;
pub mod device_pg;
pub mod discord;
pub mod password;
pub mod placement_token;
pub mod recovery;
pub mod registration;
pub mod session;
pub mod session_cache;
pub mod session_pg;

pub use authz::{
    Action, Authorized, Authorizer, Decision, DenyAll, Policy, Principal, Resource, Role,
};
pub use csrf::{CSRF_COOKIE, CSRF_FIELD, CSRF_HEADER, CsrfService};
pub use device::{
    Approval, CHAIN_TTL_SECS, ChainRecord, ChainToken, DEVICE_CODE_TTL_SECS, DeviceCode,
    DeviceFlow, DeviceRequest, DeviceStore, MemoryDeviceStore, Platform, Poll, Polled, Refresh,
    RequestView, Started, USER_CODE_CHARS, UserCode,
};
pub use device_pg::PgDeviceStore;
pub use discord::{DiscordOAuth, Pending};
pub use recovery::{Recovery, RecoveryContext, RecoveryEvent, RecoveryOutcome, RecoveryState};
pub use registration::{
    SignInOutcome, SignupOutcome, SignupRequest, hash_recovery_codes, prepare, sign_in, signup,
};
pub use session::{
    AuthLevel, AuthMethod, IssuedSession, MemorySessionStore, Session, SessionHash, SessionManager,
    SessionStore, SessionToken, clear_session_cookie, session_cookie, token_from_cookie_header,
};
pub use session_cache::SessionCache;
pub use session_pg::PgSessionStore;
