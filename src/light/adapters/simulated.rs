//! Lumière simulée : journalise les commandes, pour essayer sans matériel.

use crate::domain::{Light, LightError};

/// Lumière sans matériel (pattern **Strategy**).
#[derive(Debug)]
pub(super) struct SimulatedLight;

impl Light for SimulatedLight {
    fn set(&mut self, on: bool) -> Result<(), LightError> {
        tracing::info!(on, "simulated light");
        Ok(())
    }
}
