//! LED WS2812B pilotées par la broche MOSI d'un port SPI (`spidev`), sans root.
//!
//! Le protocole n'a qu'un fil et code chaque bit par la durée d'une impulsion. À
//! 2,4 MHz, un bit SPI dure 0,417 µs : trois bits SPI reproduisent un bit WS2812B
//! (`110` pour 1, `100` pour 0). Le noyau garantit la cadence (ADR 0009).

use std::io::{ErrorKind, Write};

use spidev::{SpiModeFlags, Spidev, SpidevOptions};

use crate::domain::{DevicePath, Light, LightError, LightSettings};

/// Fréquence SPI : trois fois les 800 kHz du protocole WS2812B.
const SPI_HZ: u32 = 2_400_000;

/// Octets nuls encadrant les couleurs : 90 × 8 bits à 2,4 MHz = 300 µs à l'état bas,
/// au-delà des 280 µs qui valident la trame sur les WS2812B récentes.
const RESET_BYTES: usize = 90;

/// Ruban WS2812B sur un port SPI.
///
/// Implémente le pattern **Adapter** : traduit [`Light`] en trames `spidev`. Le port est
/// refermé à la destruction (**RAII**).
#[derive(Debug)]
pub(super) struct Ws2812Light {
    spi: Spidev,
    device: DevicePath,
    on_frame: Vec<u8>,
    off_frame: Vec<u8>,
}

impl Ws2812Light {
    /// Ouvre et configure le port, et prépare les deux trames possibles.
    pub(super) fn open(settings: &LightSettings) -> Result<Self, LightError> {
        let device = settings.device.clone();
        let mut spi = Spidev::open(device.as_path()).map_err(|error| translate(error, &device))?;
        let options = SpidevOptions::new()
            .bits_per_word(8)
            .max_speed_hz(SPI_HZ)
            .mode(SpiModeFlags::SPI_MODE_0)
            .build();
        spi.configure(&options)
            .map_err(|error| translate(error, &device))?;
        Ok(Self {
            spi,
            device,
            on_frame: encode_frame(settings, true),
            off_frame: encode_frame(settings, false),
        })
    }
}

impl Light for Ws2812Light {
    fn set(&mut self, on: bool) -> Result<(), LightError> {
        let frame = if on { &self.on_frame } else { &self.off_frame };
        // Une seule écriture : la trame (720 octets au plus) tient dans le tampon du
        // pilote (4096 octets) ; la couper créerait une pause lue comme une fin de trame.
        let written = self
            .spi
            .write(frame)
            .map_err(|error| translate(error, &self.device))?;
        if written != frame.len() {
            return Err(LightError::Io(ErrorKind::WriteZero.into()));
        }
        Ok(())
    }
}

/// Traduit une erreur d'entrée/sortie en erreur du domaine.
fn translate(error: std::io::Error, device: &DevicePath) -> LightError {
    match error.kind() {
        ErrorKind::NotFound => LightError::DeviceNotFound(device.clone()),
        ErrorKind::PermissionDenied => LightError::PermissionDenied(device.clone()),
        _ => LightError::Io(error),
    }
}

/// Trame SPI complète : repos, couleur de chaque LED dans l'ordre vert-rouge-bleu, repos.
fn encode_frame(settings: &LightSettings, on: bool) -> Vec<u8> {
    let color = settings.color;
    let grb = [color.green, color.red, color.blue].map(|component| {
        if on {
            settings.brightness.scale(component)
        } else {
            0
        }
    });
    let mut frame = vec![0; RESET_BYTES];
    for _ in 0..settings.leds.get() {
        frame.extend(grb.into_iter().flat_map(encode_byte));
    }
    frame.resize(frame.len() + RESET_BYTES, 0);
    frame
}

/// Code un octet WS2812B (poids fort en premier) sur trois octets SPI.
fn encode_byte(byte: u8) -> [u8; 3] {
    let bits = (0..8).rev().fold(0_u32, |bits, index| {
        let symbol = if byte >> index & 1 == 1 { 0b110 } else { 0b100 };
        bits << 3 | symbol
    });
    let [_, high, middle, low] = bits.to_be_bytes();
    [high, middle, low]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::{Brightness, LedCount, LightKind};

    fn settings(leds: u8, brightness: u8, color: &str) -> LightSettings {
        LightSettings {
            kind: LightKind::Ws2812,
            device: DevicePath::new("/dev/camstream-test-missing"),
            leds: LedCount::new(leds).unwrap(),
            brightness: Brightness::new(brightness).unwrap(),
            color: color.parse().unwrap(),
        }
    }

    #[test]
    fn bits_become_three_bit_symbols() {
        assert_eq!(encode_byte(0x00), [0x92, 0x49, 0x24]);
        assert_eq!(encode_byte(0xFF), [0xDB, 0x6D, 0xB6]);
        // 1000_0001 : poids fort en premier.
        assert_eq!(encode_byte(0x81), [0xD2, 0x49, 0x26]);
    }

    #[test]
    fn frame_orders_colors_green_red_blue_with_brightness() {
        let frame = encode_frame(&settings(2, 50, "#FF0002"), true);
        assert_eq!(frame.len(), 2 * RESET_BYTES + 2 * 9);
        let led = [encode_byte(0), encode_byte(128), encode_byte(1)].concat();
        let end = RESET_BYTES + 18;
        assert_eq!(frame[RESET_BYTES..end], [led.clone(), led].concat());
        assert!(frame[..RESET_BYTES].iter().all(|byte| *byte == 0));
        assert!(frame[end..].iter().all(|byte| *byte == 0));
    }

    #[test]
    fn off_frame_blanks_every_led_and_fits_the_driver_buffer() {
        let frame = encode_frame(&settings(60, 100, "#FFFFFF"), false);
        assert_eq!(frame.len(), 720);
        assert_eq!(
            frame[RESET_BYTES..RESET_BYTES + 540],
            encode_byte(0).repeat(180)
        );
    }

    #[test]
    fn reset_lasts_at_least_280_microseconds() {
        let micros = RESET_BYTES as u64 * 8 * 1_000_000 / u64::from(SPI_HZ);
        assert!(micros >= 280, "{micros}");
    }

    #[test]
    fn missing_port_is_reported() {
        let error = Ws2812Light::open(&settings(8, 50, "#FFFFFF")).unwrap_err();
        assert!(matches!(error, LightError::DeviceNotFound(_)), "{error}");
    }
}
