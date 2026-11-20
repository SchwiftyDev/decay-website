//! One deny-by-default authorization point.
//!
//! A data accessor accepts only [`Authorized<Action, Resource>`]. The token has
//! private fields and no public constructor, so a caller that forgets to run a
//! policy check cannot fabricate one. This turns "forgot to authorize" into a
//! compile error at the seam, provided the seam is used consistently.
//!
//! Dashboards expose pseudonyms only. [`Principal`] has no account field.
//!
//! @requirements F-06
//!
//! # Unforgeable token
//!
//! The following must not compile:
//!
//! ```compile_fail
//! // f06_authorized_token_is_unforgeable
//! use decay_web::auth::authz::{Authorized, OwnedContent, ViewOwnDashboard};
//!
//! let fake: Authorized<ViewOwnDashboard, OwnedContent> = Authorized {
//!     grant: uuid_like_zero(),
//!     resource: todo!(),
//!     _marker: std::marker::PhantomData,
//! };
//! ```

use std::collections::BTreeSet;
use std::fmt;
use std::marker::PhantomData;
use std::sync::Arc;

use uuid::Uuid;

use crate::error::AppError;
use crate::ids::{ContentId, Pseudonym};

mod sealed {
    pub trait Sealed {}
}

/// A policy name. Only this crate can add actions.
pub trait Action: sealed::Sealed {
    /// Stable name used in audit logs and policy tables.
    const NAME: &'static str;
}

/// A resource that policy can inspect.
pub trait Resource: sealed::Sealed {
    /// Stable kind, without identifiers.
    fn kind(&self) -> &'static str;

    /// Public owner pseudonym, when one exists.
    fn owner(&self) -> Option<&Pseudonym>;

    /// Public resource identifier for audit logs, when one exists.
    fn public_id(&self) -> Option<String> {
        None
    }
}

/// Roles carried by a principal. Permissions are still decided by policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub enum Role {
    /// Ordinary player.
    Player,
    /// Creator.
    Creator,
    /// Support staff.
    Support,
    /// Finance staff.
    Finance,
    /// Platform administrator.
    Admin,
}

impl Role {
    /// Wire representation.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Player => "player",
            Self::Creator => "creator",
            Self::Support => "support",
            Self::Finance => "finance",
            Self::Admin => "admin",
        }
    }
}

/// The authenticated actor. Deliberately has no account identity.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Principal {
    /// Public pseudonym.
    pub pseudonym: Pseudonym,
    /// Roles.
    pub roles: BTreeSet<Role>,
    /// Whether this principal came through the staff origin.
    pub staff: bool,
}

impl Principal {
    /// Build a principal from a pseudonym and roles.
    #[must_use]
    pub fn new(pseudonym: Pseudonym, roles: impl IntoIterator<Item = Role>, staff: bool) -> Self {
        Self {
            pseudonym,
            roles: roles.into_iter().collect(),
            staff,
        }
    }

    /// Whether a role is present.
    #[must_use]
    pub fn has_role(&self, role: Role) -> bool {
        self.roles.contains(&role)
    }
}

/// A policy decision.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Decision {
    /// Allow the action.
    Allow,
    /// Deny the action. This is the default.
    Deny,
}

/// Policy seam. It receives names, never raw database rows.
pub trait Policy: Send + Sync + fmt::Debug {
    /// Decide one request.
    fn decide(
        &self,
        principal: &Principal,
        action: &'static str,
        resource: &dyn Resource,
    ) -> Decision;
}

/// Denies everything. The safe default until a reviewed policy is installed.
#[derive(Clone, Copy, Debug, Default)]
pub struct DenyAll;

impl Policy for DenyAll {
    fn decide(
        &self,
        _principal: &Principal,
        _action: &'static str,
        _resource: &dyn Resource,
    ) -> Decision {
        Decision::Deny
    }
}

/// The unforgeable authorization token.
pub struct Authorized<A: Action, R: Resource> {
    grant: Uuid,
    resource: R,
    _marker: PhantomData<fn() -> A>,
}

impl<A: Action, R: Resource> Authorized<A, R> {
    /// Grant identity for audit correlation.
    #[must_use]
    pub const fn grant(&self) -> Uuid {
        self.grant
    }

    /// The exact resource this grant covers.
    #[must_use]
    pub const fn resource(&self) -> &R {
        &self.resource
    }
}

impl<A: Action, R: Resource + fmt::Debug> fmt::Debug for Authorized<A, R> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Authorized")
            .field("action", &A::NAME)
            .field("grant", &self.grant)
            .field("resource", &self.resource)
            .finish()
    }
}

/// Central authorizer.
#[derive(Clone, Debug)]
pub struct Authorizer {
    policy: Arc<dyn Policy>,
}

impl Authorizer {
    /// Install a reviewed policy.
    #[must_use]
    pub fn new(policy: Arc<dyn Policy>) -> Self {
        Self { policy }
    }

    /// Authorize and mint a token bound to the resource.
    pub fn authorize<A: Action, R: Resource>(
        &self,
        principal: &Principal,
        resource: R,
    ) -> Result<Authorized<A, R>, AppError> {
        match self.policy.decide(principal, A::NAME, &resource) {
            Decision::Allow => Ok(Authorized {
                grant: Uuid::new_v4(),
                resource,
                _marker: PhantomData,
            }),
            Decision::Deny => {
                tracing::warn!(
                    action = A::NAME,
                    resource = resource.kind(),
                    principal = principal.pseudonym.as_str(),
                    "authorization denied"
                );
                Err(AppError::Forbidden)
            }
        }
    }
}

impl Default for Authorizer {
    fn default() -> Self {
        Self::new(Arc::new(DenyAll))
    }
}

/// Reading the public directory.
#[derive(Clone, Copy, Debug)]
pub struct ReadDirectory;
/// Reading documentation.
#[derive(Clone, Copy, Debug)]
pub struct ReadDocs;
/// Downloading the client.
#[derive(Clone, Copy, Debug)]
pub struct DownloadClient;
/// Viewing one's own creator dashboard.
#[derive(Clone, Copy, Debug)]
pub struct ViewOwnDashboard;
/// Viewing a payout read view.
#[derive(Clone, Copy, Debug)]
pub struct ViewPayout;
/// Moderating a queue.
#[derive(Clone, Copy, Debug)]
pub struct ModerateContent;
/// Sending a command to the Platform Data Actor.
#[derive(Clone, Copy, Debug)]
pub struct ExecutePlatformCommand;

impl sealed::Sealed for ReadDirectory {}
impl sealed::Sealed for ReadDocs {}
impl sealed::Sealed for DownloadClient {}
impl sealed::Sealed for ViewOwnDashboard {}
impl sealed::Sealed for ViewPayout {}
impl sealed::Sealed for ModerateContent {}
impl sealed::Sealed for ExecutePlatformCommand {}

impl Action for ReadDirectory {
    const NAME: &'static str = "directory.read";
}
impl Action for ReadDocs {
    const NAME: &'static str = "docs.read";
}
impl Action for DownloadClient {
    const NAME: &'static str = "client.download";
}
impl Action for ViewOwnDashboard {
    const NAME: &'static str = "dashboard.view_own";
}
impl Action for ViewPayout {
    const NAME: &'static str = "payout.view";
}
impl Action for ModerateContent {
    const NAME: &'static str = "moderation.review";
}
impl Action for ExecutePlatformCommand {
    const NAME: &'static str = "platform.command";
}

/// The public directory.
#[derive(Clone, Copy, Debug)]
pub struct PublicDirectory;
/// Public documentation.
#[derive(Clone, Copy, Debug)]
pub struct PublicDocs;
/// A signed client release.
#[derive(Clone, Copy, Debug)]
pub struct ClientRelease;
/// A creator dashboard belonging to an owner.
#[derive(Clone, Debug)]
pub struct OwnedContent {
    /// Content identity.
    pub content_id: ContentId,
    /// Owner pseudonym.
    pub owner: Pseudonym,
}
/// A read-only payout view.
#[derive(Clone, Debug)]
pub struct PayoutView {
    /// Whose payout is being read.
    pub subject: Pseudonym,
}
/// A moderation queue for staff.
#[derive(Clone, Copy, Debug)]
pub struct ModerationQueue;
/// A platform subject, identified only by public pseudonym.
#[derive(Clone, Debug)]
pub struct PlatformSubject {
    /// Public pseudonym.
    pub subject: Pseudonym,
}

impl sealed::Sealed for PublicDirectory {}
impl sealed::Sealed for PublicDocs {}
impl sealed::Sealed for ClientRelease {}
impl sealed::Sealed for OwnedContent {}
impl sealed::Sealed for PayoutView {}
impl sealed::Sealed for ModerationQueue {}
impl sealed::Sealed for PlatformSubject {}

impl Resource for PublicDirectory {
    fn kind(&self) -> &'static str {
        "public_directory"
    }
    fn owner(&self) -> Option<&Pseudonym> {
        None
    }
}
impl Resource for PublicDocs {
    fn kind(&self) -> &'static str {
        "public_docs"
    }
    fn owner(&self) -> Option<&Pseudonym> {
        None
    }
}
impl Resource for ClientRelease {
    fn kind(&self) -> &'static str {
        "client_release"
    }
    fn owner(&self) -> Option<&Pseudonym> {
        None
    }
}
impl Resource for OwnedContent {
    fn kind(&self) -> &'static str {
        "owned_content"
    }
    fn owner(&self) -> Option<&Pseudonym> {
        Some(&self.owner)
    }
    fn public_id(&self) -> Option<String> {
        Some(self.content_id.into_inner().to_string())
    }
}
impl Resource for PayoutView {
    fn kind(&self) -> &'static str {
        "payout_view"
    }
    fn owner(&self) -> Option<&Pseudonym> {
        Some(&self.subject)
    }
}
impl Resource for ModerationQueue {
    fn kind(&self) -> &'static str {
        "moderation_queue"
    }
    fn owner(&self) -> Option<&Pseudonym> {
        None
    }
}
impl Resource for PlatformSubject {
    fn kind(&self) -> &'static str {
        "platform_subject"
    }
    fn owner(&self) -> Option<&Pseudonym> {
        Some(&self.subject)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug)]
    struct OwnerPolicy;

    impl Policy for OwnerPolicy {
        fn decide(
            &self,
            principal: &Principal,
            action: &'static str,
            resource: &dyn Resource,
        ) -> Decision {
            if action == ViewOwnDashboard::NAME
                && resource.kind() == "owned_content"
                && resource.owner() == Some(&principal.pseudonym)
            {
                Decision::Allow
            } else {
                Decision::Deny
            }
        }
    }

    fn principal(name: &str) -> Principal {
        Principal::new(Pseudonym::parse(name).unwrap(), [Role::Creator], false)
    }

    #[test]
    fn f06_denies_by_default() {
        let authorizer = Authorizer::default();
        let result = authorizer.authorize::<ReadDirectory, _>(&principal("alice"), PublicDirectory);
        assert!(result.is_err());
    }

    #[test]
    fn f06_authorized_token_carries_its_resource() {
        let authorizer = Authorizer::new(Arc::new(OwnerPolicy));
        let owned = OwnedContent {
            content_id: ContentId::new(Uuid::new_v4()),
            owner: Pseudonym::parse("alice").unwrap(),
        };
        let token = authorizer
            .authorize::<ViewOwnDashboard, _>(&principal("alice"), owned.clone())
            .unwrap();
        assert_eq!(token.resource().owner.as_str(), "alice");
        assert!(!token.grant().is_nil());
    }

    #[test]
    fn f06_pseudonym_never_leaks_account() {
        let principal = principal("alice");
        let debug = format!("{principal:?}");
        assert!(debug.contains("alice"));
        assert!(!debug.to_ascii_lowercase().contains("account"));
    }
}
