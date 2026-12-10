//! megh's built-in model routes (docs/TPD-model-apis.md): tasks that combine several operations into one, and views
//! of a few operations with their own compact types. Each tool is named as its function.

pub mod appointment;
pub mod billing;
pub mod booking;
pub mod catalog;

use utoipa::Modify;
use utoipa_axum::router::OpenApiRouter;

use crate::auth::openapi::Grants;
use crate::auth::rest::AppContext;

/// megh's built-in model routes, each tagged by its resource. Bound only by an app that merges them.
pub fn router() -> OpenApiRouter<AppContext> {
    let mut router = booking::routes().merge(appointment::routes()).merge(catalog::routes()).merge(billing::routes());
    Grants.modify(router.get_openapi_mut());
    router
}

/// `"50.00 USD"`: the amount in the currency's own decimals, then its code.
fn money(micros: crate::billing::value::Micros, currency: &crate::billing::value::Currency) -> String {
    let money = crate::money::from_micros(micros.into(), currency.as_ref()).expect("a Currency is an ISO 4217 code");
    format!("{:.*} {}", money.currency().exponent as usize, money.amount(), money.currency().iso_alpha_code)
}
