//! Déclaration de la ligne de commande et des variables d'environnement (clap).
//!
//! Chaque option a sa variable `CAMSTREAM_*` ; la ligne de commande a priorité sur
//! l'environnement. Les valeurs par défaut sont documentées dans
//! `docs/deploiement.md` § 5 et doivent rester synchronisées avec ce fichier.

use std::net::IpAddr;
use std::num::{NonZeroU32, NonZeroUsize};
use std::path::PathBuf;

use clap::{Args, Parser, Subcommand, ValueEnum};

use crate::domain::{
    FormatPreference, LedCount, LightColor, LightKind, Resolution, SourceKind, WhiteBalance,
};

/// Ligne de commande de Camstream (les textes d'aide, techniques, sont en anglais).
#[derive(Debug, Parser)]
#[command(
    name = "camstream",
    version,
    about = "Stream a USB webcam to web browsers (MJPEG over HTTP)"
)]
pub struct Cli {
    /// Sous-commande ; sans sous-commande, l'application démarre le serveur.
    #[command(subcommand)]
    pub command: Option<CliCommand>,
    /// Adresse et port d'écoute (partagés avec `healthcheck`).
    #[command(flatten)]
    pub listen: ListenArgs,
    /// Options du serveur et de la capture.
    #[command(flatten)]
    pub serve: ServeArgs,
}

/// Sous-commandes.
#[derive(Debug, Subcommand)]
pub enum CliCommand {
    /// Interroge `/health` de l'instance locale ; code de sortie 0 si elle est saine,
    /// 1 sinon (sonde `HEALTHCHECK` de Docker).
    #[command(about = "Query /health on the local instance (exit code 0 if healthy, 1 otherwise)")]
    Healthcheck {
        /// Durée totale maximale de la sonde (connexion, envoi, lecture), en
        /// millisecondes ; doit rester inférieure au `--timeout` du `HEALTHCHECK` Docker.
        #[arg(long, env = "CAMSTREAM_HEALTHCHECK_TIMEOUT_MS", default_value_t = 2000,
              value_parser = clap::value_parser!(u64).range(1..),
              help = "Total timeout of the health check in milliseconds \
                      (keep it below the Docker HEALTHCHECK --timeout)")]
        timeout_ms: u64,
    },
}

/// Adresse d'écoute, utilisée par le serveur et par `healthcheck`.
#[derive(Debug, Args)]
pub struct ListenArgs {
    /// Adresse d'écoute HTTP (`127.0.0.1` par défaut ; l'image Docker fixe `0.0.0.0`).
    #[arg(
        long,
        env = "CAMSTREAM_BIND",
        default_value = "127.0.0.1",
        global = true,
        help = "HTTP listen address (the Docker image sets 0.0.0.0)"
    )]
    pub bind: IpAddr,
    /// Port HTTP.
    #[arg(
        long,
        env = "CAMSTREAM_PORT",
        default_value_t = 8080,
        global = true,
        help = "HTTP listen port"
    )]
    pub port: u16,
}

/// Options du serveur et de la capture.
#[derive(Debug, Args)]
pub struct ServeArgs {
    /// Type de source : webcam V4L2 ou mire synthétique (sans matériel).
    #[arg(long, env = "CAMSTREAM_SOURCE", value_enum, default_value_t = SourceArg::V4l2,
          help = "Video source: a V4L2 webcam or a synthetic test pattern (no hardware)")]
    pub source: SourceArg,
    /// Périphérique de capture V4L2.
    #[arg(
        long,
        env = "CAMSTREAM_DEVICE",
        default_value = "/dev/video0",
        help = "V4L2 capture device"
    )]
    pub device: PathBuf,
    /// Résolution demandée ; la plus grande taille proposée qui y tient est retenue,
    /// sinon la plus petite au-dessus (ADR 0008).
    #[arg(
        long,
        env = "CAMSTREAM_RESOLUTION",
        default_value = "640x480",
        help = "Requested resolution (WIDTHxHEIGHT); the largest size offered by the camera \
                that fits is used, otherwise the smallest one above"
    )]
    pub resolution: Resolution,
    /// Cadence demandée (1 à 120 i/s).
    #[arg(long, env = "CAMSTREAM_FPS", default_value_t = 15,
          value_parser = clap::value_parser!(u32).range(1..=120),
          help = "Requested frame rate (frames per second)")]
    pub fps: u32,
    /// Format de pixels : `auto` (MJPEG natif, sinon YUYV, sinon Bayer 8 bits) ou un
    /// format exigé.
    #[arg(long, env = "CAMSTREAM_FORMAT", value_enum, default_value_t = FormatArg::Auto,
          help = "Pixel format: auto = native MJPEG, else YUYV, else 8-bit Bayer \
                  (raw formats are encoded to JPEG on the device)")]
    pub format: FormatArg,
    /// Qualité JPEG de l'encodage logiciel des formats bruts (1 à 100).
    #[arg(long, env = "CAMSTREAM_JPEG_QUALITY", default_value_t = 80,
          value_parser = clap::value_parser!(u8).range(1..=100),
          help = "JPEG quality (1-100) for raw formats encoded on the device; ignored for MJPEG")]
    pub jpeg_quality: u8,
    /// Balance des blancs des formats Bayer.
    #[arg(long, env = "CAMSTREAM_WHITE_BALANCE", value_enum,
          default_value_t = WhiteBalanceArg::GrayWorld,
          help = "White balance applied to Bayer formats")]
    pub white_balance: WhiteBalanceArg,
    /// Attente maximale d'une trame avant de considérer la webcam figée (rouverte).
    #[arg(long, env = "CAMSTREAM_READ_TIMEOUT_MS", default_value_t = 2000,
          value_parser = clap::value_parser!(u64).range(1..),
          help = "Maximum wait for a frame (ms) before the camera is reopened \
                  (must be shorter than the shutdown timeout)")]
    pub read_timeout_ms: u64,
    /// Trames invalides consécutives tolérées avant de rouvrir la webcam.
    #[arg(
        long,
        env = "CAMSTREAM_MAX_CORRUPTED_FRAMES",
        default_value = "30",
        help = "Consecutive corrupted frames tolerated before the camera is reopened"
    )]
    pub max_corrupted_frames: NonZeroU32,
    /// Délai de grâce avant d'éteindre la webcam sans spectateur (0 : immédiat).
    #[arg(
        long,
        env = "CAMSTREAM_IDLE_TIMEOUT_MS",
        default_value_t = 10_000,
        help = "Grace period (ms) before turning the camera off without viewers (0: immediate)"
    )]
    pub idle_timeout_ms: u64,
    /// Nombre maximal de clients de flux simultanés (au-delà : HTTP 503).
    #[arg(
        long,
        env = "CAMSTREAM_MAX_CLIENTS",
        default_value = "10",
        help = "Maximum number of simultaneous stream clients (beyond: HTTP 503)"
    )]
    pub max_clients: NonZeroUsize,
    /// Trames conservées dans le tampon de diffusion (puissance de deux supérieure).
    #[arg(
        long,
        env = "CAMSTREAM_HUB_CAPACITY",
        default_value = "4",
        help = "Frames kept in the broadcast buffer (rounded up to a power of two)"
    )]
    pub hub_capacity: NonZeroUsize,
    /// Première attente avant reconnexion de la webcam.
    #[arg(long, env = "CAMSTREAM_RECONNECT_INITIAL_MS", default_value_t = 1000,
          value_parser = clap::value_parser!(u64).range(1..),
          help = "First wait (ms) before reconnecting the camera")]
    pub reconnect_initial_ms: u64,
    /// Attente maximale entre deux tentatives de reconnexion.
    #[arg(long, env = "CAMSTREAM_RECONNECT_MAX_MS", default_value_t = 30_000,
          value_parser = clap::value_parser!(u64).range(1..),
          help = "Maximum wait (ms) between two reconnection attempts")]
    pub reconnect_max_ms: u64,
    /// Durée maximale de l'arrêt gracieux.
    #[arg(long, env = "CAMSTREAM_SHUTDOWN_TIMEOUT_MS", default_value_t = 5000,
          value_parser = clap::value_parser!(u64).range(1..),
          help = "Maximum duration (ms) of the graceful shutdown")]
    pub shutdown_timeout_ms: u64,
    /// Éclairage par LED : désactivé (défaut), ruban WS2812B ou simulation.
    #[arg(long, env = "CAMSTREAM_LIGHT", value_enum, default_value_t = LightArg::Off,
          help = "LED light controlled from the web page (off: disabled)")]
    pub light: LightArg,
    /// Port SPI relié aux LED.
    #[arg(
        long,
        env = "CAMSTREAM_LIGHT_DEVICE",
        default_value = "/dev/spidev0.0",
        help = "SPI device driving the LEDs"
    )]
    pub light_device: PathBuf,
    /// Nombre de LED.
    #[arg(long, env = "CAMSTREAM_LIGHT_LEDS", default_value_t = 8,
          value_parser = clap::value_parser!(u8).range(1..=i64::from(LedCount::MAX)),
          help = "Number of LEDs (1-60)")]
    pub light_leds: u8,
    /// Luminosité en pourcentage.
    #[arg(long, env = "CAMSTREAM_LIGHT_BRIGHTNESS", default_value_t = 50,
          value_parser = clap::value_parser!(u8).range(1..=100),
          help = "Light brightness in percent (1-100)")]
    pub light_brightness: u8,
    /// Couleur de la lumière.
    #[arg(
        long,
        env = "CAMSTREAM_LIGHT_COLOR",
        default_value = "#FFFFFF",
        help = "Light color (#RRGGBB)"
    )]
    pub light_color: LightColor,
    /// Désactive la bannière de démarrage (`CAMSTREAM_NO_BANNER=true`).
    #[arg(
        long,
        env = "CAMSTREAM_NO_BANNER",
        help = "Do not print the startup banner"
    )]
    pub no_banner: bool,
}

/// Valeur CLI du type de source (miroir de [`SourceKind`] : `domain` ne dépend pas
/// de clap).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SourceArg {
    /// Webcam V4L2.
    #[value(help = "V4L2 webcam")]
    V4l2,
    /// Mire de test synthétique.
    #[value(help = "Synthetic test pattern, no hardware needed")]
    Synthetic,
}

impl From<SourceArg> for SourceKind {
    fn from(value: SourceArg) -> Self {
        match value {
            SourceArg::V4l2 => Self::V4l2,
            SourceArg::Synthetic => Self::Synthetic,
        }
    }
}

/// Valeur CLI de la préférence de format (miroir de [`FormatPreference`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum FormatArg {
    /// MJPEG natif si proposé, sinon YUYV, sinon Bayer 8 bits.
    #[value(help = "Native MJPEG if offered, else YUYV, else 8-bit Bayer")]
    Auto,
    /// MJPEG exigé.
    #[value(help = "Require native MJPEG (no encoding on the device)")]
    Mjpeg,
    /// YUYV exigé.
    #[value(help = "Require YUYV (encoded to JPEG on the device)")]
    Yuyv,
    /// Bayer 8 bits exigé (BA81, GBRG, GRBG ou RGGB).
    #[value(
        help = "Require 8-bit Bayer: BA81, GBRG, GRBG or RGGB (encoded to JPEG on the device)"
    )]
    Bayer,
}

impl From<FormatArg> for FormatPreference {
    fn from(value: FormatArg) -> Self {
        match value {
            FormatArg::Auto => Self::Auto,
            FormatArg::Mjpeg => Self::Mjpeg,
            FormatArg::Yuyv => Self::Yuyv,
            FormatArg::Bayer => Self::Bayer,
        }
    }
}

/// Valeur CLI de la balance des blancs (miroir de [`WhiteBalance`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum WhiteBalanceArg {
    /// Hypothèse « monde gris », lissée d'une trame à l'autre.
    #[value(help = "Gray-world automatic white balance")]
    GrayWorld,
    /// Aucune correction.
    #[value(help = "No correction (raw sensor colors)")]
    Off,
}

impl From<WhiteBalanceArg> for WhiteBalance {
    fn from(value: WhiteBalanceArg) -> Self {
        match value {
            WhiteBalanceArg::GrayWorld => Self::GrayWorld,
            WhiteBalanceArg::Off => Self::Off,
        }
    }
}

/// Valeur CLI de l'éclairage ; `off` n'a pas d'équivalent dans [`LightKind`] car
/// l'éclairage désactivé n'a pas de paramètres.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum LightArg {
    /// Éclairage désactivé : ni bouton, ni accès au matériel.
    #[value(help = "Disabled: no button, no hardware access")]
    Off,
    /// LED WS2812B sur un port SPI.
    #[value(help = "WS2812B LEDs on an SPI port")]
    Ws2812,
    /// Lumière simulée.
    #[value(help = "Simulated light, no hardware needed")]
    Simulated,
}

impl LightArg {
    /// Type de lumière activé, `None` si l'éclairage est désactivé.
    pub fn kind(self) -> Option<LightKind> {
        match self {
            Self::Off => None,
            Self::Ws2812 => Some(LightKind::Ws2812),
            Self::Simulated => Some(LightKind::Simulated),
        }
    }
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn cli_definition_is_consistent() {
        Cli::command().debug_assert();
    }
}
