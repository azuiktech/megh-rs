//! Tenancy and membership domain.

pub mod lifecycle;
pub mod member;
pub mod model;
pub mod roles;
mod routes;
pub mod tenants;

pub use lifecycle::{Change, Lifecycle, LifecycleError, Mint};
pub use member::Member;
pub use model::Tenant;
pub use roles::{Permit, Role};
pub use routes::router;
pub use tenants::{TenantError, Tenants};
