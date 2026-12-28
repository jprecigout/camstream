# 0009 — Éclairage par LED WS2812B sur le port SPI

- Statut : Proposé
- Date : 2026-12-28

## Contexte

L'utilisateur veut allumer et éteindre quelques LED WS2812B depuis la page, sur un Raspberry
Pi 3, et pouvoir désactiver complètement la fonction. Le protocole WS2812B code les bits par des
impulsions de moins d'une microseconde : un programme ordinaire ne peut pas les produire en
basculant une broche. Le conteneur reste sans root et sans `--privileged`.

## Options envisagées

| Option | Avantages | Inconvénients |
|---|---|---|
| **SPI (`spidev`)** | Cadence tenue par le matériel, sans root, un seul périphérique exposé | Bus occupé par le ruban ; `core_freq=250` sur Pi 3 |
| PWM + DMA (`rpi_ws281x`) | Solution répandue | Root et accès mémoire ; conflit avec l'audio analogique ; code C |
| ESP32 en Wi-Fi (WLED) | Ruban éloigné du Pi | Appareil et réseau supplémentaires |

## Décision

- **SPI à 2,4 MHz**, trois bits SPI par bit WS2812B, 300 µs à l'état bas autour des couleurs.
- Ports `Light` et `LightFactory` dans `domain::light` ; adaptateurs dans `light::adapters`.
- **Désactivé par défaut** (`CAMSTREAM_LIGHT=off`) : ni thread, ni ouverture de port, ni route.
- Crate `spidev` (MIT), adaptateur sûr des ioctl du noyau : `lib.rs` reste sans `unsafe`. Feature
  Cargo `ws2812`, active par défaut.
- Commandes exécutées une par une sur le thread `camstream-light`, jamais sur le runtime tokio.
- Extinction au démarrage et à l'arrêt gracieux.

## Conséquences

- L'état affiché est la dernière commande envoyée avec succès : un WS2812B ne répond pas, un
  ruban débranché est donc **indétectable**. Un port SPI absent ou refusé est signalé (`503`).
- Une panne d'éclairage ne change ni `/health` ni la vidéo ; le port est rouvert à la commande
  suivante.
- Après un arrêt brutal, les LED restent dans leur dernier état jusqu'au redémarrage.
- `/light` est la première route qui modifie un état : voir l'amendement de
  l'[ADR 0007](0007-securite-reseau-local-v1.md).
- Validation sur un Pi 3 et un ruban réels : à faire.
