//! Éclairage : service de commande (cœur, [`service`]) et lumières concrètes
//! ([`adapters`]).
//!
//! Le serveur HTTP ne dépend que de [`LightHandle`] ; seul `app` connaît les
//! adaptateurs (ADR 0001 et 0009).

pub mod adapters;
mod service;

pub use service::{LightHandle, LightService, LightState, LightThread};
