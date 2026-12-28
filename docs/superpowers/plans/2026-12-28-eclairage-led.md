# Éclairage LED — plan de réalisation

**But :** commander des LED WS2812B depuis la page Camstream, désactivées par défaut.
**Fiche :** `docs/superpowers/specs/2026-12-28-eclairage-led-design.md`
**Architecture :** port `Light` + `LightFactory` (domaine), service sur un thread dédié (canal de
commandes, état publié par `watch`), adaptateurs SPI et simulé, routes `/light`.

## Contraintes globales

- Règles de `CLAUDE.md` : code anglais, commentaires français, patterns documentés, fmt/clippy/tests.
- `CAMSTREAM_LIGHT` vaut `off` par défaut ; 1 à 60 LED (8), 1 à 100 % (50), `#RRGGBB` (`#FFFFFF`).
- Pas de `unsafe`, pas d'écriture SPI sur le runtime tokio, aucune incidence sur la vidéo.

## Points de vigilance (chacun a son test)

1. Port SPI absent au démarrage : la vidéo fonctionne, `/light` répond 503, la commande suivante réessaie.
2. Deux commandes simultanées : exécutées l'une après l'autre, état final cohérent.
3. Corps invalide, trop gros ou sans type JSON : refusé (4xx), LED inchangées.
4. Requête d'un autre site : pré-vérification sans en-tête CORS.
5. Arrêt avec LED allumées : extinction envoyée avant la fin du processus.

## Tâches

- [x] **1. Domaine et configuration** — `src/domain/light.rs`, `src/config/{cli,mod}.rs`.
  `LightSettings { kind, device, leds, brightness, color }`, `AppConfig::light: Option<LightSettings>`.
- [x] **2. Adaptateurs** — `src/light/adapters/{mod,ws2812,simulated}.rs`.
  `encode_frame(&LightSettings, on: bool) -> Vec<u8>`, `ConfiguredLightFactory`.
- [x] **3. Service** — `src/light/service.rs`.
  `LightService::new(factory)`, `handle()`, `spawn()` ; `LightHandle::{state, set}` ; `LightThread::stop`.
- [x] **4. HTTP et cycle de vie** — `src/server/light.rs`, `src/app.rs`, `tests/light.rs`.
- [x] **5. Page** — bouton, message d'erreur, relecture toutes les 3 s ; vérification dans un navigateur.
- [x] **6. Déploiement et documentation** — compose, README, ADR 0007 amendé et 0009, architecture, patterns.
