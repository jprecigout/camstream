//! Adaptateurs de lumière et leur fabrique.

mod simulated;
#[cfg(feature = "ws2812")]
mod ws2812;

use crate::domain::{Light, LightError, LightFactory, LightKind, LightSettings};
use simulated::SimulatedLight;

/// Fabrique concrète choisissant l'adaptateur selon `LightSettings::kind`.
///
/// Implémente le pattern **Factory** : seul point du code qui connaît les types
/// concrets de lumière.
#[derive(Debug, Clone)]
pub struct ConfiguredLightFactory {
    settings: LightSettings,
}

impl ConfiguredLightFactory {
    /// Crée la fabrique pour les paramètres donnés.
    pub fn new(settings: LightSettings) -> Self {
        Self { settings }
    }
}

impl LightFactory for ConfiguredLightFactory {
    fn create(&self) -> Result<Box<dyn Light>, LightError> {
        match self.settings.kind {
            LightKind::Simulated => Ok(Box::new(SimulatedLight)),
            #[cfg(feature = "ws2812")]
            LightKind::Ws2812 => Ok(Box::new(ws2812::Ws2812Light::open(&self.settings)?)),
            #[cfg(not(feature = "ws2812"))]
            LightKind::Ws2812 => Err(LightError::NotAvailable(LightKind::Ws2812)),
        }
    }
}
