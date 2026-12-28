# Éclairage par ruban de LED — fiche de conception

- Statut : validée le 2026-12-28
- Date : 2026-12-28

## Intention

Allumer et éteindre, depuis la page Camstream, quelques LED WS2812B reliées au Raspberry Pi 3.
But supposé (à corriger si besoin) : éclairer ce que filme la webcam.

## Objectifs

- Un bouton « Lumière » sous la vidéo, dans le même état sur tous les navigateurs ouverts.
- **LED désactivables dans la configuration, et désactivées par défaut** : ni bouton, ni accès au
  matériel, ni changement pour une installation existante.
- Une panne d'éclairage n'interrompt jamais la vidéo.

**Hors périmètre** : couleur et luminosité réglables dans la page, effets, minuterie, allumage
automatique, mot de passe.

## Approches étudiées

| Approche | Pour | Contre |
|---|---|---|
| **SPI direct (retenue)** | Sans root, un seul périphérique à ouvrir au conteneur | Réglage `core_freq=250` ; le ruban occupe le bus SPI |
| PWM + DMA | Méthode la plus répandue | Root et accès mémoire, contraires aux règles du projet ; bloque l'audio analogique |
| ESP32 en Wi-Fi (WLED) | Ruban éloigné du Pi | Un appareil de plus à alimenter et à maintenir |

## Configuration

Dans `docker-compose.yml` (variables d'environnement), avec l'option de ligne de commande équivalente :

| Variable | Défaut | Rôle |
|---|---|---|
| `CAMSTREAM_LIGHT` | `off` | `off` : LED désactivées ; `ws2812` : ruban réel ; `simulated` : essai sans matériel |
| `CAMSTREAM_LIGHT_DEVICE` | `/dev/spidev0.0` | Port SPI |
| `CAMSTREAM_LIGHT_LEDS` | `8` | Nombre de LED, de 1 à 60 |
| `CAMSTREAM_LIGHT_BRIGHTNESS` | `50` | Luminosité en %, de 1 à 100 |
| `CAMSTREAM_LIGHT_COLOR` | `#FFFFFF` | Couleur `#RRGGBB` |

Une valeur hors limites est refusée au démarrage, comme pour les options existantes.

Extrait prévu. Les lignes propres au ruban restent commentées, car Docker refuse de démarrer le
conteneur si `/dev/spidev0.0` n'existe pas sur le Pi :

```yaml
    devices:
      - "/dev/video0:/dev/video0"
      # - "/dev/spidev0.0:/dev/spidev0.0"   # à décommenter avec CAMSTREAM_LIGHT: ws2812
    group_add:
      - "video"
      # - "<GID>"                           # stat -c %g /dev/spidev0.0
    environment:
      CAMSTREAM_LIGHT: "off"                # off | ws2812 | simulated
      CAMSTREAM_LIGHT_LEDS: "8"
      CAMSTREAM_LIGHT_BRIGHTNESS: "50"
```

## Comportement

- Les LED sont éteintes au démarrage et à l'arrêt normal. Après un arrêt brutal, elles peuvent
  rester allumées jusqu'au redémarrage de Camstream.
- L'éclairage est indépendant des spectateurs : il reste allumé jusqu'à ce qu'on l'éteigne.
- Le bouton montre la **dernière commande envoyée avec succès**. Un WS2812B ne renvoie aucune
  information : Camstream détecte un port SPI absent ou refusé, **pas un ruban débranché**.
- En cas d'erreur SPI, un message s'affiche près du bouton, la vidéo continue et la commande
  suivante réessaie d'ouvrir le port.
- Chaque page relit l'état toutes les 3 secondes environ.

```mermaid
flowchart LR
    Nav[Navigateur] -->|"GET / PUT /light"| HTTP[Serveur HTTP]
    HTTP --> Service[Service d'éclairage]
    Service --> Port{{"Port Light"}}
    Port --> SPI["Adaptateur WS2812B (SPI)"]
    Port --> Sim[Adaptateur simulé]
```

## API et sécurité

- `GET /light` renvoie `{"on": false}` ; `PUT /light` reçoit `{"on": true}`.
- Avec `CAMSTREAM_LIGHT=off`, `/light` répond `404` et la page n'affiche pas le bouton.
- Une erreur matérielle renvoie `503` sur `/light`, sans changer `/health`.
- `PUT` avec un corps JSON et aucun en-tête CORS : le navigateur bloque une commande lancée par un
  autre site.
- La politique CSP s'ouvre d'un seul cran, `connect-src 'self'`.
- L'ADR 0007 (« uniquement des routes `GET` ») est à amender. Toute personne du réseau local peut
  commander la lumière : accepté en v1.

## Contraintes techniques

- SPI à 2,4 MHz, 3 bits SPI par bit WS2812B, ordre des couleurs GRB, puis au moins 280 µs à l'état bas.
- `lib.rs` interdit `unsafe` : l'accès SPI passe par une crate, dans une feature Cargo dédiée.
- L'écriture SPI est bloquante : jamais sur le runtime tokio, et une seule commande à la fois.
- Un port (trait) **Strategy**, une **Factory** et des **Adapters**, documentés dans
  `docs/design-patterns.md`.

## Matériel (à documenter dans `docs/deploiement.md`)

- Pi : activer le SPI et ajouter `core_freq=250` à `config.txt`, puis redémarrer.
- Données : GPIO 10 (broche 19) → convertisseur 74AHCT125 → résistance 330 Ω → DIN.
- Jusqu'à 8 LED : 5 V sur la broche 2 ou 4, masse sur la broche 6, bloc secteur du Pi de 2,5 A.
  Au-delà : alimentation 5 V séparée, masses reliées.
- Câblage et coupe hors tension.

## Tests

- Trame SPI : ordre GRB, luminosité, nombre de LED, extinction.
- Configuration : défauts, limites, `off` sans aucun accès au matériel.
- HTTP : état partagé, `404` si désactivé, `503` en cas d'erreur, vidéo non affectée.
- Arrêt : LED éteintes. Sur le Pi : essai réel, qui reste à faire par l'utilisateur.

## Laissé au développeur

Choix de la crate SPI, noms internes, détails visuels du bouton (charte existante) ; un nouvel ADR
consigne la décision SPI.
