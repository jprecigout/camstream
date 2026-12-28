//! Commande de la lumière : `GET /light` (état) et `PUT /light` (allumer, éteindre).
//!
//! Routes montées seulement si l'éclairage est activé ; sinon `/light` répond `404` et
//! la page n'affiche pas le bouton. `PUT` avec un corps JSON impose une pré-vérification
//! aux navigateurs : sans en-tête CORS, un autre site ne peut pas envoyer de commande.

use axum::extract::{DefaultBodyLimit, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use serde::{Deserialize, Serialize};

use crate::light::{LightHandle, LightState};

/// Taille maximale du corps d'une commande, en octets.
const MAX_COMMAND_BYTES: usize = 256;

/// Corps de `PUT /light` (pattern **DTO**).
#[derive(Debug, Clone, Copy, Deserialize)]
struct LightCommand {
    on: bool,
}

/// État JSON de la lumière (pattern **DTO**).
#[derive(Debug, Serialize)]
struct LightReport {
    /// Dernière commande réussie.
    on: bool,
    /// Erreur de la dernière commande.
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// Routes de l'éclairage, à fusionner avec le routeur principal.
pub(super) fn routes(light: LightHandle) -> Router {
    Router::new()
        .route("/light", get(read).put(write))
        .layer(DefaultBodyLimit::max(MAX_COMMAND_BYTES))
        .with_state(light)
}

/// Handler `GET /light`.
async fn read(State(light): State<LightHandle>) -> Response {
    report(light.state())
}

/// Handler `PUT /light`.
async fn write(State(light): State<LightHandle>, Json(command): Json<LightCommand>) -> Response {
    report(light.set(command.on).await)
}

/// `200`, ou `503` si la dernière commande a échoué.
fn report(state: LightState) -> Response {
    let status = if state.fault.is_some() {
        StatusCode::SERVICE_UNAVAILABLE
    } else {
        StatusCode::OK
    };
    let body = Json(LightReport {
        on: state.on,
        error: state.fault,
    });
    (status, [(header::CACHE_CONTROL, "no-store")], body).into_response()
}
