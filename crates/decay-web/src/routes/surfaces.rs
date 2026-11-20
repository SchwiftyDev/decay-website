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
    /// Stacked listing rails.
    Listings,
    /// Recent standalone Recommended wall.
    Recent,
    /// Favourites standalone Recommended wall.
    Favourites,
    /// Popular standalone Recommended wall.
    Popular,
    /// Trending standalone Recommended wall.
    Trending,
    /// Promising standalone Recommended wall.
    Promising,
    /// Recommended standalone Recommended wall.
    DiscoverRecommended,
    /// Listing-category discovery walls.
    DiscoverySection,
    /// Numeric user placeholder redirect.
    User,
    /// A user profile shell shared by every account.
    Profile,
    /// The character customization shell.
    Character,
    /// The exchange catalog shell.
    Exchange,
    /// Numeric game placeholder redirect.
    Game,
    /// Server-rendered Recommended batches.
    RecommendedFeed,
    /// Content-addressed static assets.
    Assets,
    /// Robots policy.
    Robots,
    /// Liveness probe.
    Live,
    /// Readiness probe.
    Ready,
}

impl PublicSurface {
    /// Every public surface, in a stable order.
    pub const ALL: [Self; 20] = [
        Self::Root,
        Self::Home,
        Self::Listings,
        Self::Recent,
        Self::Favourites,
        Self::Popular,
        Self::Trending,
        Self::Promising,
        Self::DiscoverRecommended,
        Self::DiscoverySection,
        Self::User,
        Self::Profile,
        Self::Character,
        Self::Exchange,
        Self::Game,
        Self::RecommendedFeed,
        Self::Assets,
        Self::Robots,
        Self::Live,
        Self::Ready,
    ];

    /// Route path registered on the public listener.
    #[must_use]
    pub const fn path(self) -> &'static str {
        match self {
            Self::Root => "/",
            Self::Home => "/home",
            Self::Listings => "/listings",
            Self::Recent => "/recent",
            Self::Favourites => "/discover/favourites",
            Self::Popular => "/discover/popular",
            Self::Trending => "/discover/trending",
            Self::Promising => "/discover/promising",
            Self::DiscoverRecommended => "/discover/recommended",
            Self::DiscoverySection => "/discovery/{section}",
            Self::User => "/users/{id}",
            Self::Profile => "/users/{id}/{username}",
            Self::Character => "/character",
            Self::Exchange => "/exchange",
            Self::Game => "/games/{id}",
            Self::RecommendedFeed => "/recommended-feed",
            Self::Assets => "/assets/{hash}/{*path}",
            Self::Robots => "/robots.txt",
            Self::Live => "/healthz",
            Self::Ready => "/readyz",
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
        assert_eq!(PublicSurface::ALL.len(), 20);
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
