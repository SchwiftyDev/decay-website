//! Exhaustive registry of mounted HTTP surfaces.
//!
//! Adding a route means adding a variant here and a mount in the corresponding
//! router. Full product surfaces are deliberately absent; the only page shells
//! are home, listings, the standalone Recommended walls, and the placeholder
//! profile.
//!
//! @requirements F-02

/// A surface on the public listener.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PublicSurface {
    /// Bare-origin redirect to the canonical home path.
    Root,
    /// Foundation signpost.
    Home,
    /// Retired listings page; a permanent redirect to the market.
    Listings,
    /// Site-wide search over the market, reached from the topbar form.
    Search,
    /// The market's newest view.
    Recent,
    /// The signed-in account's saved assets.
    Favourites,
    /// Retired discovery wall; a permanent redirect to the market.
    Popular,
    /// Retired discovery wall; a permanent redirect to the market.
    Trending,
    /// Retired discovery wall; a permanent redirect to the market.
    Promising,
    /// Retired discovery wall; a permanent redirect to the market.
    DiscoverRecommended,
    /// Retired listing-category walls; permanent redirects to the market.
    DiscoverySection,
    /// Numeric user profile redirect to the account's canonical handle URL.
    User,
    /// The signed-in account's own profile, at a path that never needs a number.
    MyProfile,
    /// A user profile rendered from the account row.
    Profile,
    /// The character customization shell.
    Character,
    /// The saved look record: the engine and editor read and write one appearance (D3).
    CharacterRecord,
    /// Name the active look, so it can be worn again later (D7).
    CharacterPresetSave,
    /// Wear a named preset.
    CharacterPresetApply,
    /// Delete a named preset.
    CharacterPresetDelete,
    /// Restore an earlier look from the revision history.
    CharacterRevisionRestore,
    /// The exchange market shell.
    Exchange,
    /// Numeric game placeholder redirect.
    Game,
    /// Content-addressed static assets.
    Assets,
    /// Robots policy.
    Robots,
    /// Liveness probe.
    Live,
    /// Readiness probe.
    Ready,
    /// Account creation form.
    Signup,
    /// Sign-in form.
    Login,
    /// One launch handoff: a code and a deep link (P4).
    Play,
    /// Redeem a launch code with a launcher device chain (A4).
    PlayExchange,
    /// Ask what became of a launch, and let a launcher report how far it got (G5).
    PlayStatus,
    /// Start an editor device authorization (A2).
    DeviceStart,
    /// Collect an approved editor device authorization (A2).
    DeviceToken,
    /// Rotate an editor's refresh chain (A2).
    DeviceRefresh,
    /// Read whether an editor's chain is still live, without rotating it (A2).
    DeviceStatus,
    /// Revoke an editor's refresh chain from the editor itself (A2).
    DeviceRevoke,
    /// Mint the device token a shard handshake carries, bound to this device's key (`R-DELEGATED-KEYS`).
    DevicePlacementToken,
    /// Approve an editor from a signed-in browser (A2).
    DeviceApprove,
    /// Account, storage, sessions and erasure, as one page with tabs (A3).
    Settings,
    /// Download the account-owned data as one JSON snapshot (F-23).
    SettingsExport,
    /// The erase write, posted from Settings (A3).
    SettingsDelete,
    /// The signed-in account's own row (A5).
    Me,
    /// Begin a Discord sign-in.
    DiscordStart,
    /// Finish a Discord sign-in.
    DiscordCallback,
    /// Sign this browser out (A3).
    Signout,
    /// The one page a Discord-created account sees before it is finished.
    Welcome,
    /// Sign out every browser session and editor (A3).
    SettingsSignoutAll,
    /// Revoke one signed-in editor (A3).
    SettingsDeviceRevoke,
    /// Change the password, which ends every session and editor (A3).
    SettingsSecurity,
    /// Signed shard presence batch (A5).
    Presence,
    /// The signed-in account's own presence (A5).
    MePresence,
    /// The owner's dashboard: live presence and daily analytics (A5, A6).
    CreatorAnalytics,
    /// Put a game's head back to the record it replaced (I7). Owner only, compare-and-swap on the expected head.
    CreatorRollback,
    /// Move a game to another handle (I7). Owner only; the game number never moves.
    CreatorRename,
    /// Start a publish with a signed ticket (A7).
    PublishTicket,
    /// Reserve storage for a batch of objects (A7).
    UploadReserve,
    /// Publish one head: compare-and-swap on the previous manifest hash (R-MANIFEST-PUBLISH).
    PublishManifest,
    /// One game's current head, which is the name -> manifest hash a launcher reads.
    GameManifest,
    /// The asset market read API (D1).
    Market,
    /// The browsable market of published assets.
    MarketPage,
    /// One asset's page.
    AssetPage,
    /// Save or unsave one asset.
    Favourite,
    /// Wear one of the platform's garments from its market page.
    WearAsset,
    /// Every visible published game, one page at a time.
    Games,
    /// Claim a name, posted from the form on the list page: the publish path's first step.
    ///
    /// It is its own path rather than a second verb on `/games`, because two surfaces on one path would make
    /// one address mean a public read and a session write at once, and the register cannot describe both.
    ClaimGame,
    /// Claim a name over JSON for an editor or a script: the same step, one content type.
    CreateGame,
    /// One game's page, its documents and its launch form, addressed by its number. The name after it is cosmetic.
    GamePage,
    /// Mint one launch code from a game's page.
    GamePlay,
    /// Finish a launch after signing in: the same attempt, a fresh code (G5).
    GamePlayResume,
    /// The friends list and the form that sends a request.
    Friends,
    /// Incoming friend requests, which is the same page.
    FriendRequests,
    /// Send a friend request by handle.
    FriendRequest,
    /// Accept a pending request.
    FriendAccept,
    /// Remove a friend, withdraw a request or decline one.
    FriendRemove,
    /// Follow a profile's owner.
    Follow,
    /// Stop following a profile's owner.
    Unfollow,
}

impl PublicSurface {
    /// Every public surface, in a stable order.
    pub const ALL: [Self; 76] = [
        Self::Root,
        Self::Home,
        Self::Listings,
        Self::Search,
        Self::Recent,
        Self::Favourites,
        Self::Popular,
        Self::Trending,
        Self::Promising,
        Self::DiscoverRecommended,
        Self::DiscoverySection,
        Self::User,
        Self::MyProfile,
        Self::Profile,
        Self::Character,
        Self::CharacterRecord,
        Self::CharacterPresetSave,
        Self::CharacterPresetApply,
        Self::CharacterPresetDelete,
        Self::CharacterRevisionRestore,
        Self::Exchange,
        Self::Game,
        Self::Assets,
        Self::Robots,
        Self::Live,
        Self::Ready,
        Self::Signup,
        Self::Login,
        Self::Play,
        Self::PlayExchange,
        Self::PlayStatus,
        Self::DeviceStart,
        Self::DeviceToken,
        Self::DeviceRefresh,
        Self::DeviceStatus,
        Self::DeviceRevoke,
        Self::DevicePlacementToken,
        Self::DeviceApprove,
        Self::Settings,
        Self::SettingsExport,
        Self::SettingsDelete,
        Self::Me,
        Self::DiscordStart,
        Self::DiscordCallback,
        Self::Signout,
        Self::Welcome,
        Self::SettingsSignoutAll,
        Self::SettingsDeviceRevoke,
        Self::SettingsSecurity,
        Self::Presence,
        Self::MePresence,
        Self::CreatorAnalytics,
        Self::CreatorRollback,
        Self::CreatorRename,
        Self::PublishTicket,
        Self::UploadReserve,
        Self::PublishManifest,
        Self::GameManifest,
        Self::Market,
        Self::MarketPage,
        Self::AssetPage,
        Self::Favourite,
        Self::WearAsset,
        Self::Games,
        Self::ClaimGame,
        Self::CreateGame,
        Self::GamePage,
        Self::GamePlay,
        Self::GamePlayResume,
        Self::Friends,
        Self::FriendRequests,
        Self::FriendRequest,
        Self::FriendAccept,
        Self::FriendRemove,
        Self::Follow,
        Self::Unfollow,
    ];

    /// Route path registered on the public listener.
    #[must_use]
    pub const fn path(self) -> &'static str {
        match self {
            Self::Root => "/",
            Self::Home => "/home",
            Self::Listings => "/listings",
            Self::Search => "/search",
            Self::Recent => "/recent",
            Self::Favourites => "/discover/favourites",
            Self::Popular => "/discover/popular",
            Self::Trending => "/discover/trending",
            Self::Promising => "/discover/promising",
            Self::DiscoverRecommended => "/discover/recommended",
            Self::DiscoverySection => "/discovery/{section}",
            Self::User => "/users/{id}",
            Self::MyProfile => "/users/me",
            Self::Profile => "/users/{id}/{username}",
            Self::Character => "/character",
            Self::CharacterRecord => "/v1/character",
            Self::CharacterPresetSave => "/character/presets",
            Self::CharacterPresetApply => "/character/presets/{id}/apply",
            Self::CharacterPresetDelete => "/character/presets/{id}/delete",
            Self::CharacterRevisionRestore => "/character/revisions/{revision}/restore",
            Self::Exchange => "/exchange",
            Self::Game => "/games/{id}",
            Self::Assets => "/assets/{hash}/{*path}",
            Self::Robots => "/robots.txt",
            Self::Live => "/healthz",
            Self::Ready => "/readyz",
            Self::Signup => "/signup",
            Self::Login => "/login",
            Self::Play => "/v1/play",
            Self::PlayExchange => "/v1/play/exchange",
            Self::PlayStatus => "/v1/play/status",
            Self::DeviceStart => "/v1/editor/device",
            Self::DeviceToken => "/v1/editor/device/token",
            Self::DeviceRefresh => "/v1/editor/device/refresh",
            Self::DeviceStatus => "/v1/editor/device/status",
            Self::DeviceRevoke => "/v1/editor/device/revoke",
            Self::DevicePlacementToken => "/v1/editor/device/placement-token",
            Self::DeviceApprove => "/auth/device",
            Self::Settings => "/settings",
            Self::SettingsExport => "/settings/export",
            Self::SettingsDelete => "/settings/delete",
            Self::Me => "/v1/me",
            Self::DiscordStart => "/auth/discord/start",
            Self::DiscordCallback => "/auth/discord/callback",
            Self::Signout => "/signout",
            Self::Welcome => "/welcome",
            Self::SettingsSignoutAll => "/settings/signout-all",
            Self::SettingsDeviceRevoke => "/settings/devices/revoke",
            Self::SettingsSecurity => "/settings/security",
            Self::Presence => "/v1/presence",
            Self::MePresence => "/v1/me/presence",
            Self::CreatorAnalytics => "/creators/{handle}/analytics",
            Self::CreatorRollback => "/creators/{handle}/rollback",
            Self::CreatorRename => "/creators/{handle}/rename",
            Self::PublishTicket => "/v1/publish/ticket",
            Self::UploadReserve => "/v1/upload/reserve",
            Self::PublishManifest => "/v1/publish/manifest",
            Self::GameManifest => "/v1/games/{handle}/manifest",
            Self::Market => "/v1/market",
            Self::MarketPage => "/market",
            Self::AssetPage => "/market/{id}",
            Self::WearAsset => "/market/{id}/wear",
            Self::Favourite => "/market/favourite",
            Self::Games => "/games",
            Self::ClaimGame => "/claim",
            Self::CreateGame => "/v1/games",
            Self::GamePage => "/games/{number}/{handle}",
            Self::GamePlay => "/games/{number}/{handle}/play",
            Self::GamePlayResume => "/games/{number}/{handle}/play/resume",
            Self::Friends => "/friends",
            Self::FriendRequests => "/friends/requests",
            Self::FriendRequest => "/friends/request",
            Self::FriendAccept => "/friends/accept",
            Self::FriendRemove => "/friends/remove",
            Self::Follow => "/users/follow",
            Self::Unfollow => "/users/unfollow",
        }
    }
}

/// A surface on the admin listener.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AdminSurface {
    /// Minimal admin index.
    Index,
    /// Liveness probe.
    Live,
    /// Readiness probe.
    Ready,
    /// Prometheus exposition.
    Metrics,
}

impl AdminSurface {
    /// Every admin surface, in a stable order.
    pub const ALL: [Self; 4] = [Self::Index, Self::Live, Self::Ready, Self::Metrics];

    /// Route path registered on the admin listener.
    #[must_use]
    pub const fn path(self) -> &'static str {
        match self {
            Self::Index => "/",
            Self::Live => "/healthz",
            Self::Ready => "/readyz",
            Self::Metrics => "/metrics",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f02_every_surface_has_a_mount() {
        assert_eq!(PublicSurface::ALL.len(), 76);
        assert_eq!(AdminSurface::ALL.len(), 4);
        for surface in PublicSurface::ALL {
            assert!(!surface.path().is_empty());
        }
        for surface in AdminSurface::ALL {
            assert!(!surface.path().is_empty());
        }
    }

    #[test]
    fn f02_route_paths_are_unique() {
        let mut public = PublicSurface::ALL
            .iter()
            .map(|surface| surface.path())
            .collect::<Vec<_>>();
        public.sort_unstable();
        public.dedup();
        assert_eq!(public.len(), PublicSurface::ALL.len());

        let mut admin = AdminSurface::ALL
            .iter()
            .map(|surface| surface.path())
            .collect::<Vec<_>>();
        admin.sort_unstable();
        admin.dedup();
        assert_eq!(admin.len(), AdminSurface::ALL.len());
    }
}
