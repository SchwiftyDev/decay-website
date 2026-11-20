//! Authentication and authorization seams.
//!
//! @requirements F-04, F-05, F-06, F-07, F-12

pub mod authz;
pub mod csrf;
pub mod password;
pub mod recovery;
pub mod session;
pub mod session_cache;
pub mod session_pg;

pub use authz::{
    Action, Authorized, Authorizer, Decision, DenyAll, Policy, Principal, Resource, Role,
};
pub use csrf::{CSRF_COOKIE, CSRF_FIELD, CSRF_HEADER, CsrfService};
pub use recovery::{Recovery, RecoveryContext, RecoveryEvent, RecoveryOutcome, RecoveryState};
pub use session::{
    AuthLevel, AuthMethod, IssuedSession, MemorySessionStore, Session, SessionHash, SessionManager,
    SessionStore, SessionToken, clear_session_cookie, session_cookie, token_from_cookie_header,
};
pub use session_cache::SessionCache;
pub use session_pg::PgSessionStore;
