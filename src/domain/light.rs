//! Ports (traits) et paramètres de l'éclairage : le cœur commande une lumière sans
//! savoir s'il s'agit de LED WS2812B ou d'une simulation (ADR 0009).

use std::fmt;
use std::str::FromStr;

use super::device::DevicePath;

/// Lumière commandable, indépendante du matériel.
///
/// Implémente le pattern **Strategy** : le service d'éclairage ne connaît que ce trait.
/// `set` est **bloquant** : il n'est appelé que depuis le thread d'éclairage, jamais
/// depuis le runtime tokio.
pub trait Light: Send {
    /// Allume ou éteint la lumière.
    fn set(&mut self, on: bool) -> Result<(), LightError>;
}

/// Fabrique de lumières, appelée au démarrage puis après chaque erreur.
///
/// Implémente le pattern **Factory** : le service peut rouvrir le périphérique sans
/// connaître son type.
pub trait LightFactory: Send {
    /// Ouvre la lumière configurée.
    fn create(&self) -> Result<Box<dyn Light>, LightError>;
}

/// Erreurs d'éclairage ; aucune n'interrompt la diffusion vidéo.
#[derive(Debug, thiserror::Error)]
pub enum LightError {
    /// Le port n'existe pas (SPI non activé, périphérique non transmis au conteneur).
    #[error("light device not found: {0}")]
    DeviceNotFound(DevicePath),
    /// Droits insuffisants sur le port (groupe absent du conteneur).
    #[error("permission denied on light device: {0}")]
    PermissionDenied(DevicePath),
    /// Le type demandé n'est pas compilé dans ce binaire (feature Cargo absente).
    #[error("light kind {0} is not available in this build")]
    NotAvailable(LightKind),
    /// Autre erreur d'entrée/sortie.
    #[error("light I/O error: {0}")]
    Io(#[source] std::io::Error),
}

/// Type de lumière activé par la configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LightKind {
    /// LED WS2812B pilotées par un port SPI.
    Ws2812,
    /// Lumière simulée (journalisée), sans matériel.
    Simulated,
}

impl fmt::Display for LightKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Ws2812 => "ws2812",
            Self::Simulated => "simulated",
        })
    }
}

/// Nombre de LED commandées, de 1 à [`LedCount::MAX`] (pattern **Newtype**).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LedCount(u8);

impl LedCount {
    /// Longueur du ruban entier de l'utilisateur ; borne aussi la consommation.
    pub const MAX: u8 = 60;

    /// `None` hors de `1..=MAX`.
    pub fn new(count: u8) -> Option<Self> {
        (1..=Self::MAX).contains(&count).then_some(Self(count))
    }

    /// Nombre de LED.
    pub fn get(self) -> u8 {
        self.0
    }
}

/// Luminosité en pourcentage, de 1 à 100 (pattern **Newtype**).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Brightness(u8);

impl Brightness {
    /// `None` hors de `1..=100`.
    pub fn new(percent: u8) -> Option<Self> {
        (1..=100).contains(&percent).then_some(Self(percent))
    }

    /// Pourcentage.
    pub fn get(self) -> u8 {
        self.0
    }

    /// Applique la luminosité à une composante de couleur (arrondi au plus proche).
    pub fn scale(self, component: u8) -> u8 {
        let scaled = (u16::from(component) * u16::from(self.0) + 50) / 100;
        // Au plus 255 : le pourcentage ne dépasse pas 100.
        u8::try_from(scaled).unwrap_or(u8::MAX)
    }
}

/// Couleur RVB 24 bits, lue au format `#RRGGBB` (pattern **Newtype**).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LightColor {
    /// Rouge.
    pub red: u8,
    /// Vert.
    pub green: u8,
    /// Bleu.
    pub blue: u8,
}

/// Couleur mal formée.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("expected a color as #RRGGBB, for example #FFFFFF")]
pub struct ParseLightColorError;

impl FromStr for LightColor {
    type Err = ParseLightColorError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        let digits = text.strip_prefix('#').ok_or(ParseLightColorError)?;
        if digits.len() != 6 || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(ParseLightColorError);
        }
        let value = u32::from_str_radix(digits, 16).map_err(|_| ParseLightColorError)?;
        let [_, red, green, blue] = value.to_be_bytes();
        Ok(Self { red, green, blue })
    }
}

/// Paramètres de l'éclairage activé (absents quand les LED sont désactivées).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LightSettings {
    /// Type de lumière.
    pub kind: LightKind,
    /// Port SPI (sans effet en simulation).
    pub device: DevicePath,
    /// Nombre de LED.
    pub leds: LedCount,
    /// Luminosité à l'allumage.
    pub brightness: Brightness,
    /// Couleur à l'allumage.
    pub color: LightColor,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_requires_the_exact_format() {
        assert_eq!(
            "#FF8c01".parse(),
            Ok(LightColor {
                red: 0xFF,
                green: 0x8C,
                blue: 0x01
            })
        );
        for text in [
            "", "#", "FFFFFF", "#FFF", "#FFFFFFF", "#+FFFFF", "#éàè", "white",
        ] {
            assert_eq!(
                text.parse::<LightColor>(),
                Err(ParseLightColorError),
                "{text}"
            );
        }
    }

    #[test]
    fn limits_are_enforced() {
        assert!(LedCount::new(0).is_none() && LedCount::new(61).is_none());
        assert_eq!(LedCount::new(60).unwrap().get(), 60);
        assert!(Brightness::new(0).is_none() && Brightness::new(101).is_none());
        assert_eq!(Brightness::new(50).unwrap().scale(255), 128);
        assert_eq!(Brightness::new(100).unwrap().scale(255), 255);
        assert_eq!(Brightness::new(1).unwrap().scale(0), 0);
    }
}
