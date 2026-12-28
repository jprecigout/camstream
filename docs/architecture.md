# Architecture de Camstream

> Statut : **v1 implémentée** (branche `feat/v1`), plus les **formats bruts** (Bayer, YUYV)
> convertis en JPEG et la négociation automatique (branche `feat/formats-bruts`,
> [ADR 0008](adr/0008-formats-bruts-et-conversion-jpeg.md)). Les décisions sont tracées dans
> les ADR [0001](adr/0001-architecture-hexagonale-et-decoupage-en-modules.md) à
> [0008](adr/0008-formats-bruts-et-conversion-jpeg.md). Les signatures Rust de ce document reflètent le
> code ; les corps de fonctions sont omis. Les écarts avec la conception initiale sont listés au
> [§ 11](#11-écarts-entre-la-conception-initiale-et-limplémentation). Toute modification d'un
> **port** (trait) ou d'une frontière entre modules passe par une revue d'architecture.
> Les mesures sur Raspberry Pi du [spike 0001](spikes/0001-v4l.md) restent à faire : les valeurs
> par défaut documentées sont conservées en attendant.

## 1. Vue d'ensemble

Camstream lit les trames JPEG d'une webcam USB via V4L2 et les rediffuse, sans ré-encodage,
à plusieurs navigateurs sous forme de flux MJPEG (`multipart/x-mixed-replace`). Si la webcam
ne propose pas de MJPEG (cas de la caméra de l'utilisateur, Bayer `GRBG` uniquement), les
trames brutes (YUYV, Bayer 8 bits) sont converties en JPEG sur le Pi, dans le thread de
capture ([ADR 0008](adr/0008-formats-bruts-et-conversion-jpeg.md)).

Exigences principales :

| Exigence | Réponse architecturale |
|---|---|
| Pas de ré-encodage sur le Pi | MJPEG natif de la webcam relayé tel quel, choisi en priorité ([ADR 0002](adr/0002-transport-mjpeg-multipart.md)) |
| Webcam sans MJPEG (Bayer, YUYV) | Négociation sur les capacités énumérées, conversion JPEG logicielle dans l'adaptateur (`FrameEncoder`), contrat « trames JPEG » du port inchangé ([ADR 0008](adr/0008-formats-bruts-et-conversion-jpeg.md)) |
| Plusieurs clients, clients lents non bloquants | `FrameHub` sur `tokio::sync::broadcast` borné, trames sautées en cas de retard ([ADR 0004](adr/0004-distribution-des-trames-et-concurrence.md)) |
| Capture V4L2 bloquante | Thread OS dédié, jamais sur le runtime tokio |
| Webcam débranchée / rebranchée | `CaptureSupervisor` + `FrameSourceFactory`, reconnexion avec attente exponentielle |
| Webcam éteinte sans spectateur | Capture à la demande : compteur d'abonnés du `FrameHub`, délai de grâce, état `Idle` ([ADR 0006](adr/0006-capture-a-la-demande.md)) |
| Usage réseau local uniquement (v1) | Pas d'authentification ni de TLS, écoute `127.0.0.1` par défaut hors conteneur ([ADR 0007](adr/0007-securite-reseau-local-v1.md)) |
| Arrêt propre sur `SIGTERM` | `CancellationToken` racine, arrêt gracieux d'axum, join du thread de capture avec délai maximal |
| Testabilité sans matériel | Ports `FrameSource` / `FrameSourceFactory`, source synthétique |
| Évolutivité (WebRTC, multi-caméras) | Nouveaux adaptateurs abonnés au `FrameHub` ; un hub par caméra |

### Vue de contexte

```mermaid
flowchart LR
    User(["Utilisateur"]) -->|"navigateur web"| Browser["Navigateur"]
    Browser -->|"HTTP GET / et /stream.mjpg"| Camstream["Camstream<br/>(conteneur Docker sur Raspberry Pi)"]
    Docker["Moteur Docker"] -->|"HEALTHCHECK /health<br/>SIGTERM à l'arrêt"| Camstream
    Camstream -->|"V4L2 ioctl + mmap"| Webcam["Webcam USB<br/>/dev/video0"]
```

## 2. Découpage en modules

Une seule crate `camstream` (bibliothèque + binaire), organisée en architecture hexagonale
([ADR 0001](adr/0001-architecture-hexagonale-et-decoupage-en-modules.md)).

```text
src/
├── main.rs              # point d'entrée : config, logs, runtime, signaux, codes de sortie (anyhow)
├── lib.rs               # expose les modules (tests d'intégration) ; #![forbid(unsafe_code)]
├── app.rs               # racine de composition : App, BoundApp, Outcome (anyhow)
├── banner.rs            # Banner : texte de la bannière de démarrage (dégradé du logo), affiché par main
├── domain/              # CŒUR — types et ports, aucune dépendance technique
│   ├── mod.rs
│   ├── frame.rs         # Frame, Resolution, Fps, SequenceNumber, PixelFormat, BayerPattern,
│   │                    # JpegQuality, ParseResolutionError
│   ├── device.rs        # DevicePath, CaptureSettings, SourceKind, FormatPreference,
│   │                    # EncodingSettings, WhiteBalance
│   ├── light.rs         # ports Light, LightFactory ; LightSettings, LedCount, Brightness (ADR 0009)
│   └── source.rs        # ports FrameSource, FrameSourceFactory ; CaptureError, Recovery,
│                        # SourceDescription, FrameEncoding
├── stream/              # CŒUR — distribution des trames et supervision
│   ├── mod.rs
│   ├── hub.rs           # FrameHub, FrameSubscriber, DemandReceiver, HubCapacity
│   ├── status.rs        # SourceStatus, StatusReceiver
│   └── supervisor.rs    # CaptureSupervisor, SupervisorSettings, BackoffPolicy, CaptureHandle,
│                        # CaptureThreadError, PanicGuard (privé)
├── capture/             # ADAPTATEURS de source
│   ├── mod.rs
│   ├── factory.rs       # SourceFactory (Factory)
│   ├── jpeg.rs          # complete_jpeg_len : vérification SOI/EOI, retrait du bourrage
│   ├── negotiation.rs   # port CapabilityQuery, CapabilityTable, FourCc, SizeRange,
│   │                    # IntervalRange, choose_format/resolution/fps, negotiate (ADR 0008)
│   ├── convert/         # conversion des tampons en JPEG (ADR 0008)
│   │   ├── mod.rs       # port FrameEncoder (Strategy), JpegPassthrough, RawJpegEncoder
│   │   │                # (Pipeline), RawLayout, RawFormat, encoder_for (Factory)
│   │   ├── bayer.rs     # demosaic_bilinear (4 motifs, bords par réflexion), mosaic,
│   │   │                # BayerColor et color_at (géométrie des photosites)
│   │   ├── yuyv.rs      # yuyv_to_rgb (BT.601 entier), rgb_to_yuyv
│   │   └── white_balance.rs # GrayWorld (balance des blancs « monde gris », Bayer)
│   ├── synthetic.rs     # SyntheticSource (mire JPEG embarquée, assets/synthetic/), Pacer
│   ├── synthetic_raw.rs # SyntheticRawSource (mire GRBG ou YUYV convertie en JPEG)
│   └── v4l2/            # feature Cargo « v4l2 » (par défaut)
│       ├── mod.rs       # open_source(settings)
│       ├── device.rs    # V4l2Device<S> (Typestate) : Opened -> Configured -> V4l2Source ;
│       │                # DeviceCapabilities (impl CapabilityQuery, ioctl ENUM_*)
│       ├── source.rs    # V4l2Source : impl FrameSource (Adapter, RAII)
│       ├── errno.rs     # map_open_error, map_io_error (traduction des errno)
│       ├── guard.rs     # guarded() : appels v4l sous catch_unwind -> DriverFault
│       └── release.rs   # Released<T> : Drop de v4l sous catch_unwind (RAII)
├── light/               # ÉCLAIRAGE (ADR 0009)
│   ├── mod.rs
│   ├── service.rs       # cœur : LightService, LightHandle, LightState, LightThread
│   └── adapters/        # adaptateurs de lumière
│       ├── mod.rs       # ConfiguredLightFactory (Factory)
│       ├── ws2812.rs    # Ws2812Light : LED sur port SPI (feature Cargo « ws2812 », par défaut)
│       └── simulated.rs # SimulatedLight : sans matériel
├── server/              # ADAPTATEUR HTTP (axum)
│   ├── mod.rs           # ServerBuilder, Server, BoundServer, ServerError
│   ├── routes.rs        # routeur : /, /camstream.js, /camstream.css, /favicon.svg,
│   │                    # /logo.svg, /stream.mjpg, /health ; /light si l'éclairage est activé
│   │                    # ServerState (privé) ; couche d'en-têtes de sécurité
│   ├── security.rs      # add_security_headers (nosniff, CSP, X-Frame-Options, Referrer-Policy)
│   ├── mjpeg.rs         # corps multipart en streaming, MaxClients, ClientLimiter (Semaphore, RAII)
│   ├── health.rs        # HealthReport (DTO serde) + client healthcheck (sous-commande)
│   ├── light.rs         # GET et PUT /light (DTO serde)
│   ├── net.rs           # TcpOptions, apply_tcp_options (keepalive, TCP_USER_TIMEOUT, NODELAY)
│   ├── index.html       # page minimale (include_str!), sans code en ligne (CSP)
│   ├── camstream.js     # script de la page (masque l'attente, relance le flux, commande la lumière)
│   └── camstream.css    # style de la page (charte du logo)
└── config/              # lecture et validation de la configuration
    ├── mod.rs           # Command (Serve / Healthcheck), AppConfig, HealthcheckConfig, ConfigError
    └── cli.rs           # Cli (clap derive + env), enums miroirs SourceArg / FormatArg /
                         # WhiteBalanceArg

tests/
├── support/mod.rs       # ScriptedFactory / ScriptedSource, TestApp, client HTTP, MultipartReader
├── supervisor.rs        # capture à la demande, grâce, reconnexion, Fatal, panique, arrêt
├── http.rs              # bout en bout : page, multipart, 503, /health, healthcheck, arrêt
├── lifecycle.rs         # codes de sortie : arrêt, erreur fatale, panique, lecture bloquée
├── security.rs          # en-têtes de sécurité sur toutes les réponses, page compatible CSP
├── light.rs             # /light : état partagé, port absent, commandes refusées, extinction
├── healthcheck.rs       # binaire `camstream healthcheck` : sain 0, failed 1, absent 1
├── raw_formats.rs       # bout en bout GRBG 324x240 et YUYV : négociation, JPEG décodable, /health
└── slow_client.rs       # client qui ne lit plus : trames sautées, capture non bloquée

assets/synthetic/        # 10 images JPEG 640x480 de la mire (scripts/generate_synthetic_frames.py)
```

La conversion des formats bruts (`capture/convert/`) remplace le repli YUYV « phase 2 »
(`encoder.rs`, feature `yuyv`) de la conception initiale : elle est toujours compilée et
couvre aussi le Bayer 8 bits ([ADR 0008](adr/0008-formats-bruts-et-conversion-jpeg.md)).

### Graphe de dépendances entre modules

Les flèches indiquent « dépend de ». Le cœur (`domain`, `stream`) ne dépend d'aucun
adaptateur ni d'aucune crate technique (V4L2, HTTP, CLI).

```mermaid
flowchart TB
    main["main.rs / app<br/>(racine de composition)"]
    config["config<br/>(clap)"]
    server["server<br/>(adaptateur HTTP, axum)"]
    capture["capture<br/>(adaptateurs de source, v4l)"]
    stream["stream<br/>(cœur : FrameHub, CaptureSupervisor)"]
    domain["domain<br/>(cœur : Frame, ports, erreurs)"]

    main --> config
    main --> server
    main --> capture
    main --> stream
    main --> light
    light["light<br/>(LightService ; adaptateurs SPI et simulé)"]
    light --> domain
    config --> domain
    server --> stream
    server --> light
    server --> domain
    capture --> domain
    stream --> domain

    classDef core fill:#e8f4ea,stroke:#2e7d32
    classDef adapter fill:#e3f2fd,stroke:#1565c0
    class domain,stream core
    class server,capture adapter
```

### Ports et adaptateurs

| Port (trait, dans le cœur) | Rôle | Adaptateurs |
|---|---|---|
| `FrameSource` | Fournir la prochaine trame JPEG (appel bloquant) | `V4l2Source`, `SyntheticSource`, sources de test (`ScriptedSource` dans `tests/`) |
| `FrameSourceFactory` | (Re)créer une source ; utilisé à chaque reconnexion | `SourceFactory` (choix V4L2 / synthétique), fabriques de test |
| `Light` / `LightFactory` | Allumer, éteindre ; rouvrir après une erreur | `Ws2812Light` (SPI), `SimulatedLight`, `FakeLight` (tests) ; `ConfiguredLightFactory` |
| *(interne à `capture`)* `CapabilityQuery` | Énumérer formats, tailles, cadences pour la négociation | `DeviceCapabilities` (ioctl V4L2), `CapabilityTable` (tests, mire brute) |
| *(interne à `capture`)* `FrameEncoder` | Transformer un tampon de capture en JPEG | `JpegPassthrough` (MJPEG), `RawJpegEncoder` (YUYV, Bayer) |
| *(côté entrant)* `FrameHub` / `FrameSubscriber` | API du cœur consommée par les transports | `server::mjpeg` aujourd'hui ; WebSocket/WebRTC demain |

`CapabilityQuery` et `FrameEncoder` sont des ports **internes aux adaptateurs de source** :
ils ne sont pas dans `domain` car le cœur ne voit jamais de trame brute ni de capacité de
périphérique ; seul le résultat (trames JPEG, `SourceDescription`) traverse la frontière.

`FrameHub` n'est volontairement **pas** un trait : c'est le cœur lui-même. Les transports en
dépendent directement (sens autorisé adaptateur → cœur) et les tests utilisent un vrai
`FrameHub` alimenté par une source synthétique, ce qui rend un mock inutile.

### Composants à l'exécution

```mermaid
flowchart LR
    subgraph Host["Raspberry Pi"]
        Cam["Webcam USB"]
        subgraph Container["Conteneur camstream"]
            subgraph CaptureThread["Thread OS camstream-capture"]
                Sup["CaptureSupervisor"]
                Src["V4l2Source<br/>(impl FrameSource)"]
                Enc["FrameEncoder<br/>(conversion JPEG si brut)"]
            end
            subgraph Runtime["Runtime tokio"]
                Hub[("FrameHub<br/>broadcast borné")]
                Status[("watch SourceStatus")]
                Demand[("watch nombre d'abonnés")]
                Router["Routeur axum"]
                C1["Tâche client 1<br/>flux MJPEG"]
                C2["Tâche client N<br/>flux MJPEG"]
                Health["Handler /health"]
            end
            Token{{"CancellationToken"}}
        end
    end
    Cam -->|"mmap V4L2"| Src
    Sup -->|"next_frame()"| Src
    Src -->|"tampon mmap emprunté"| Enc
    Sup -->|"publish(Frame)"| Hub
    Sup -->|"send_replace(status)"| Status
    Hub -->|"subscribe et drop"| Demand
    Demand -->|"premier client, plus de client"| Sup
    Hub --> C1
    Hub --> C2
    Status --> Health
    Router --> C1
    Router --> C2
    Router --> Health
    Token -.->|"annulation"| Sup
    Token -.->|"annulation"| Router
    Token -.->|"annulation"| C1
    Token -.->|"annulation"| C2
    C1 -->|"multipart JPEG"| B1["Navigateur 1"]
    C2 -->|"multipart JPEG"| B2["Navigateur N"]
```

## 3. Types et ports (signatures proposées)

### 3.1 `domain::frame` — trames et newtypes

```rust
//! Types métier décrivant une trame vidéo et ses caractéristiques.

use bytes::Bytes;
use std::num::NonZeroU32;
use std::time::Instant;

/// Résolution d'image en pixels (largeur × hauteur), toujours non nulle.
///
/// Implémente le pattern **Newtype** : impossible de confondre largeur et hauteur
/// ou de construire une résolution nulle. Analysée depuis la forme « 640x480 ».
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Resolution {
    width: NonZeroU32,
    height: NonZeroU32,
}

impl Resolution {
    /// Construit une résolution ; `None` si une dimension est nulle (`const` : utilisable
    /// pour des constantes vérifiées à la compilation).
    pub const fn new(width: u32, height: u32) -> Option<Self>;
    /// Largeur en pixels.
    pub fn width(&self) -> u32;
    /// Hauteur en pixels.
    pub fn height(&self) -> u32;
}

/// Analyse « LARGEURxHAUTEUR » (ex. « 1280x720 »).
impl std::str::FromStr for Resolution {
    type Err = ParseResolutionError;
    fn from_str(s: &str) -> Result<Self, Self::Err>;
}

/// Nombre d'images par seconde demandé ou négocié (**Newtype**, non nul).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Fps(NonZeroU32);

impl Fps {
    pub const fn new(fps: u32) -> Option<Self>;
    pub fn get(self) -> u32;
    /// Intervalle théorique entre deux images (`1 / fps`).
    pub fn frame_interval(self) -> Duration;
}

/// Numéro de séquence monotone d'une trame, attribué par la source (**Newtype**).
///
/// Permet aux clients et aux logs de détecter les trames sautées.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct SequenceNumber(u64);

impl SequenceNumber {
    pub fn new(value: u64) -> Self;
    pub fn get(self) -> u64;
    /// Numéro suivant (saturant).
    pub fn next(self) -> Self;
}

/// Disposition 2x2 des filtres d'un capteur Bayer (`BA81` = BGGR, `GBRG`, `GRBG`, `RGGB`).
///
/// Vocabulaire seulement : la géométrie des photosites (`BayerColor`, `color_at`) est
/// un détail de l'algorithme et vit dans `capture::convert::bayer` ; l'ordre de
/// préférence des motifs (`BAYER_PREFERENCE`) dans `capture::negotiation`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BayerPattern { Bggr, Gbrg, Grbg, Rggb }

/// Format de pixels négocié avec le périphérique.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PixelFormat {
    /// Images JPEG compressées par la webcam (format privilégié, sans ré-encodage).
    Mjpeg,
    /// YUV 4:2:2 entrelacé, converti puis encodé en JPEG par logiciel (ADR 0008).
    Yuyv,
    /// Mosaïque Bayer 8 bits, débayerisée puis encodée en JPEG par logiciel (ADR 0008).
    Bayer8(BayerPattern),
}

impl PixelFormat {
    /// `MJPEG`, `YUYV`, `BA81`, `GBRG`, `GRBG`, `RGGB` (logs, `/health`).
    pub fn as_str(self) -> &'static str;
    /// Vrai pour MJPEG (aucun encodage logiciel).
    pub fn is_compressed(self) -> bool;
}

/// Qualité JPEG de l'encodage logiciel, 1 à 100 (**Newtype**) ; `DEFAULT` = 80.
pub struct JpegQuality(u8);

/// Trame vidéo **encodée en JPEG**, prête à être diffusée.
///
/// Le contenu est un `Bytes` à comptage de références : cloner une `Frame` pour
/// N clients ne copie jamais l'image (essentiel sur Raspberry Pi).
#[derive(Debug, Clone)]
pub struct Frame {
    data: Bytes,
    resolution: Resolution,
    sequence: SequenceNumber,
    captured_at: Instant,
}

impl Frame {
    /// Construit une trame à partir de données JPEG déjà encodées (instant de capture :
    /// maintenant).
    pub fn new(data: Bytes, resolution: Resolution, sequence: SequenceNumber) -> Self;
    /// Variante avec l'instant de capture explicite : pris au retrait du tampon du
    /// pilote, **avant** la conversion logicielle (la latence inclut l'encodage).
    pub fn captured(data: Bytes, resolution: Resolution, sequence: SequenceNumber,
                    captured_at: Instant) -> Self;
    /// Données JPEG (partagées, sans copie).
    pub fn data(&self) -> &Bytes;
    /// Résolution de l'image.
    pub fn resolution(&self) -> Resolution;
    /// Numéro de séquence attribué par la source.
    pub fn sequence(&self) -> SequenceNumber;
    /// Instant de capture (horloge monotone), utile pour mesurer la latence.
    pub fn captured_at(&self) -> Instant;
}
```

### 3.2 `domain::device` — paramètres de capture

```rust
//! Paramètres de capture indépendants de toute bibliothèque V4L2.

use std::path::PathBuf;
use std::time::Duration;

/// Chemin d'un périphérique vidéo (ex. `/dev/video0`) (**Newtype**).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DevicePath(PathBuf);

/// Type de source à instancier par la fabrique.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// Webcam réelle via V4L2.
    V4l2,
    /// Mire de test JPEG générée sans matériel (démonstration, CI).
    Synthetic,
}

/// Préférence de format de pixels demandée par la configuration (`CAMSTREAM_FORMAT`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum FormatPreference {
    /// MJPEG natif si proposé, sinon YUYV, sinon Bayer 8 bits (défaut).
    #[default]
    Auto,
    /// MJPEG exigé : erreur fatale si la webcam ne le propose pas.
    Mjpeg,
    /// YUYV exigé (conversion logicielle, coûteuse en CPU).
    Yuyv,
    /// Bayer 8 bits exigé (premier de BA81, GBRG, GRBG, RGGB proposé).
    Bayer,
}

/// Balance des blancs des formats Bayer : `GrayWorld` (défaut) ou `Off`.
pub enum WhiteBalance { GrayWorld, Off }

/// Encodage JPEG logiciel des formats bruts (ignoré en MJPEG natif).
pub struct EncodingSettings {
    pub quality: JpegQuality,          // CAMSTREAM_JPEG_QUALITY, défaut 80
    pub white_balance: WhiteBalance,   // CAMSTREAM_WHITE_BALANCE, défaut gray-world
}

/// Paramètres complets nécessaires pour créer une source.
///
/// Produit par le module `config`, consommé par la fabrique de `capture` :
/// ainsi `capture` ne dépend pas de `config`.
#[derive(Debug, Clone)]
pub struct CaptureSettings {
    /// Type de source.
    pub kind: SourceKind,
    /// Périphérique à ouvrir (ignoré par la source synthétique).
    pub device: DevicePath,
    /// Résolution demandée (le pilote peut en imposer une proche).
    pub resolution: Resolution,
    /// Cadence demandée.
    pub fps: Fps,
    /// Format de pixels souhaité.
    pub format: FormatPreference,
    /// Encodage JPEG logiciel des formats bruts.
    pub encoding: EncodingSettings,
    /// Délai maximal d'attente d'une trame avant `CaptureError::Timeout`.
    pub read_timeout: Duration,
}
```

### 3.3 `domain::source` — ports de capture et erreurs

```rust
//! Ports (traits) de capture : abstractions que le cœur utilise sans connaître V4L2.

/// Source de trames vidéo, indépendante du matériel.
///
/// Implémente le pattern **Strategy** : le superviseur de capture ne connaît que ce
/// trait, ce qui permet de remplacer la webcam par une source synthétique ou de test.
///
/// Contrat :
/// - `next_frame` est **bloquant** : il ne doit être appelé que depuis le thread de
///   capture, jamais depuis le runtime tokio ;
/// - il rend la main au plus tard après le `read_timeout` configuré ;
/// - les trames renvoyées sont **toujours encodées en JPEG** ;
/// - la libération du périphérique se fait à la destruction de la source (**RAII**).
pub trait FrameSource: Send {
    /// Lit la prochaine trame disponible (bloquant, borné par le délai de lecture).
    fn next_frame(&mut self) -> Result<Frame, CaptureError>;

    /// Décrit les paramètres effectivement négociés (format, résolution, cadence).
    fn description(&self) -> SourceDescription;
}

/// Fabrique de sources, appelée au démarrage puis à chaque reconnexion.
///
/// Implémente le pattern **Factory** (fabrique abstraite à une méthode) : le
/// superviseur peut recréer une source après une déconnexion sans connaître son type.
pub trait FrameSourceFactory: Send {
    /// Crée et démarre une nouvelle source prête à produire des trames.
    fn create(&self) -> Result<Box<dyn FrameSource>, CaptureError>;
}

/// Erreurs de capture, typées pour permettre une politique de reprise.
///
/// Pas de `#[from] std::io::Error` : chaque adaptateur traduit explicitement les `errno`.
#[derive(Debug, thiserror::Error)]
pub enum CaptureError {
    /// Le périphérique n'existe pas (pas encore branché ou chemin erroné).
    #[error("video device not found: {0}")]
    DeviceNotFound(DevicePath),
    /// Le périphérique a disparu pendant la capture (ENODEV, câble USB retiré).
    #[error("video device disconnected")]
    Disconnected,
    /// Droits insuffisants (utilisateur hors du groupe `video`, `--device` absent).
    #[error("permission denied on video device: {0}")]
    PermissionDenied(DevicePath),
    /// Le nœud n'est pas un périphérique de capture en streaming (ex. nœud de
    /// métadonnées `/dev/video1` d'une webcam UVC).
    #[error("not a streaming video capture device: {0}")]
    NotACaptureDevice(DevicePath),
    /// Aucun format proposé ne correspond à la préférence ; `offered` liste l'offre
    /// de la caméra (« GRBG 162x120, 324x240 ») pour un diagnostic explicite.
    #[error("no pixel format matching preference {preference}; the camera offers: {offered}")]
    UnsupportedFormat { preference: FormatPreference, offered: String },
    /// Résolution négociée inutilisable par la conversion (Bayer < 2x2, côté > 65 535,
    /// plus de 4096x4096 pixels).
    #[error("resolution {resolution} cannot be converted to JPEG: {reason}")]
    UnsupportedResolution { resolution: Resolution, reason: &'static str },
    /// Type de source non compilé dans ce binaire (feature `v4l2` absente).
    #[error("source kind {0} is not available in this build")]
    SourceNotAvailable(SourceKind),
    /// Aucune trame reçue dans le délai imparti.
    #[error("timed out waiting for a frame")]
    Timeout,
    /// Trame invalide (JPEG tronqué, tampon vide, drapeau d'erreur du pilote) : on la jette.
    #[error("corrupted frame")]
    CorruptedFrame,
    /// Trop de trames invalides consécutives (produite par le superviseur) : Reopen.
    #[error("{consecutive} consecutive corrupted frames")]
    CorruptedStream { consecutive: u32 },
    /// Panique interceptée dans la bibliothèque d'accès au pilote : Reopen (§ 7.2).
    #[error("video driver library failed during {operation}: {message}")]
    DriverFault { operation: &'static str, message: String },
    /// Autre erreur d'entrée/sortie du pilote (dont `EINVAL`, `EBUSY`).
    #[error("video I/O error")]
    Io(#[source] std::io::Error),
}

/// Action de reprise associée à une erreur de capture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    /// Ignorer et relire (trame isolée perdue).
    Skip,
    /// Fermer la source et la recréer après une attente (déconnexion).
    Reopen,
    /// Erreur non récupérable : arrêter l'application (code de sortie non nul).
    Fatal,
}

impl CaptureError {
    /// Classe l'erreur selon la politique de reprise (voir § 6).
    pub fn recovery(&self) -> Recovery;
}

/// Caractéristiques effectives d'une source démarrée.
///
/// Défini dans `domain` (et non dans `stream`) car il est renvoyé par le port
/// `FrameSource::description` : le placer dans `stream` créerait une dépendance
/// `domain` → `stream` interdite. Pas de `serde` ici : la forme JSON est un DTO de
/// `server::health` (voir § 3.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceDescription {
    /// Nom lisible (ex. carte de la webcam, « synthetic »).
    pub name: String,
    /// Format natif négocié (avant conversion éventuelle).
    pub pixel_format: PixelFormat,
    /// Résolution effective.
    pub resolution: Resolution,
    /// Cadence effective, ou seulement demandée selon `fps_origin`.
    pub fps: Fps,
    /// `Confirmed` (retour de `S_PARM`, cadence propre de la mire) ou `Requested`
    /// (pilote sans réglage de cadence : `S_PARM` en `ENOTTY`/`EINVAL`).
    pub fps_origin: FpsOrigin,
    /// Origine des JPEG diffusés.
    pub encoding: FrameEncoding,
}

/// Cadence confirmée par la source ou seulement demandée (jamais présentée comme
/// négociée dans `/health` si le pilote ne l'a pas confirmée).
pub enum FpsOrigin { Confirmed, Requested }

/// `Native` (MJPEG relayé) ou `Software { quality }` (encodé sur le Pi).
pub enum FrameEncoding { Native, Software { quality: JpegQuality } }
```

Remarques d'implémentation :

- `DevicePath` implémente `Display` (via `Path::display`) pour les messages
  `#[error("... {0}")]` : `PathBuf` n'implémente pas `Display`.
- `#[from] std::io::Error` a été retiré de `Io` : l'adaptateur V4L2 convertit explicitement
  (`capture::v4l2::errno::map_open_error` à l'ouverture, `map_io_error` ensuite), pour que
  `ENODEV` devienne `Disconnected`, `EACCES`/`EPERM` `PermissionDenied`, etc.
- `SourceDescription` implémente `Display` (« Cam (MJPEG 640x480 @ 15 fps) », ou
  « Cam (GRBG 324x240 @ 15 fps, software JPEG q80) ») pour les logs.

### 3.4 `stream` — diffuseur, état et superviseur

```rust
//! Cœur de distribution : publie les trames capturées vers N abonnés et expose
//! la demande (nombre d'abonnés) au superviseur de capture.

use std::num::NonZeroUsize;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, watch};
use tokio_util::sync::CancellationToken;

/// Capacité du tampon de diffusion, en trames (**Newtype**, non nulle).
#[derive(Debug, Clone, Copy)]
pub struct HubCapacity(NonZeroUsize);

/// Diffuseur de trames vers un nombre quelconque d'abonnés.
///
/// Implémente le pattern **Observer / Publish-Subscribe** au-dessus de
/// `tokio::sync::broadcast` : l'émetteur ne bloque jamais, un abonné lent saute
/// des trames au lieu de ralentir les autres. Tient aussi le compteur d'abonnés
/// (la « demande »), publié par `watch`, qui pilote la capture à la demande.
/// Cloner le hub est peu coûteux.
#[derive(Debug, Clone)]
pub struct FrameHub {
    sender: broadcast::Sender<Frame>,
    // `watch::Sender` est `Clone` : chaque abonné en garde un clone pour décrémenter
    // la demande dans son `Drop`, sans `Arc` supplémentaire.
    demand: watch::Sender<usize>,
}

impl FrameHub {
    /// Crée un hub dont le tampon conserve au plus `capacity` trames.
    pub fn new(capacity: HubCapacity) -> Self;

    /// Publie une trame (synchrone, non bloquant, appelable hors runtime).
    ///
    /// Renvoie le nombre d'abonnés ; 0 n'est pas une erreur (trame jetée).
    pub fn publish(&self, frame: Frame) -> usize;

    /// Crée un nouvel abonné qui recevra les trames publiées à partir de maintenant.
    ///
    /// Incrémente la demande (`send_modify`) : le superviseur est réveillé s'il
    /// attendait un premier client.
    pub fn subscribe(&self) -> FrameSubscriber;

    /// Nombre d'abonnés actuellement vivants (valeur du compteur de demande).
    pub fn subscriber_count(&self) -> usize;

    /// Observateur de la demande, destiné au `CaptureSupervisor`.
    pub fn demand(&self) -> DemandReceiver;
}

/// Abonné au flux de trames.
///
/// **RAII** : sa destruction désabonne le récepteur `broadcast` **et** décrémente la
/// demande ; c'est le seul chemin de décrément, donc le compteur ne peut pas dériver.
/// Volontairement non `Clone`.
#[derive(Debug)]
pub struct FrameSubscriber {
    receiver: broadcast::Receiver<Frame>,
    demand: watch::Sender<usize>,
    skipped: u64,
}

impl FrameSubscriber {
    /// Attend la prochaine trame.
    ///
    /// En cas de retard (`Lagged`), les trames perdues sont comptées et la lecture
    /// reprend avec la suivante disponible. Renvoie `None` si le hub est fermé.
    pub async fn next_frame(&mut self) -> Option<Frame>;

    /// Nombre total de trames sautées par cet abonné (client lent).
    pub fn skipped_frames(&self) -> u64;
}

impl Drop for FrameSubscriber {
    /// Décrémente la demande (`send_modify` avec `saturating_sub`).
    fn drop(&mut self);
}

/// Observateur du nombre d'abonnés du hub (**Observer**, côté superviseur).
///
/// Indépendant du transport : tout abonné compte, qu'il vienne du flux MJPEG ou
/// d'un futur transport WebRTC.
#[derive(Debug, Clone)]
pub struct DemandReceiver {
    receiver: watch::Receiver<usize>,
}

impl DemandReceiver {
    /// Nombre d'abonnés courant (lecture non bloquante, utilisable entre deux trames).
    pub fn subscriber_count(&self) -> usize;
    /// Se résout dès qu'au moins un abonné existe (immédiatement si c'est déjà le cas).
    pub async fn wait_for_subscribers(&mut self);
    /// Se résout dès que plus aucun abonné n'existe.
    pub async fn wait_for_no_subscribers(&mut self);
    // Si le hub entier a disparu, ces attentes ne se résolvent jamais (la demande ne
    // peut plus changer) : elles sont toujours combinées au jeton d'annulation.
}

/// État observable de la capture, publié via `tokio::sync::watch`.
///
/// Aucun `serde` : `/health` le convertit en DTO (`server::health::HealthReport`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceStatus {
    /// Sonde de démarrage ou ouverture de la source en cours.
    Starting,
    /// Aucun abonné : webcam fermée, en attente du premier client.
    Idle,
    /// Trames en cours de production (y compris pendant le délai de grâce).
    Streaming { source: SourceDescription },
    /// Source perdue alors que des clients attendent ; nouvelle tentative prévue.
    Reconnecting { attempt: u32, last_error: String },
    /// Erreur fatale : l'application va s'arrêter.
    Failed { reason: String },
    /// Arrêt demandé et terminé.
    Stopped,
}

/// Politique d'attente exponentielle entre deux tentatives de reconnexion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]   // Default = DEFAULT
pub struct BackoffPolicy {
    initial: Duration,
    max: Duration,
}

impl BackoffPolicy {
    /// 1 s, doublée à chaque échec, plafonnée à 30 s.
    pub const DEFAULT: Self;
    /// `max` est relevé à `initial` s'il lui est inférieur.
    pub fn new(initial: Duration, max: Duration) -> Self;
    /// Délai avant la tentative numéro `attempt` (1, 2, 4… plafonné à `max`).
    pub fn delay(&self, attempt: u32) -> Duration;
}

/// Réglages du superviseur, regroupés pour garder un constructeur lisible.
/// `Default` : attente exponentielle 1 s → 30 s, délai de grâce 10 s, 30 trames
/// invalides consécutives au plus.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SupervisorSettings {
    /// Attente entre deux tentatives de reconnexion.
    pub backoff: BackoffPolicy,
    /// Délai de grâce avant d'éteindre la webcam après le départ du dernier client
    /// (`Duration::ZERO` : arrêt immédiat).
    pub idle_timeout: Duration,
    /// Trames invalides consécutives au-delà desquelles la source est rouverte
    /// (`CaptureError::CorruptedStream`) ; compteur remis à zéro à chaque trame valide.
    pub max_corrupted_frames: NonZeroU32,
}

/// Superviseur de capture : capture à la demande, boucle de lecture, reconnexion.
///
/// S'exécute dans un **thread OS dédié** car `FrameSource::next_frame` est bloquant.
/// Dépend uniquement des ports `FrameSourceFactory` / `FrameSource` (inversion de
/// dépendances) : il ignore tout de V4L2 et du transport HTTP.
pub struct CaptureSupervisor {
    factory: Box<dyn FrameSourceFactory>,
    hub: FrameHub,
    demand: DemandReceiver,
    status: watch::Sender<SourceStatus>,
    settings: SupervisorSettings,
    // Permet des attentes interruptibles (`block_on` + `select!`) depuis le thread
    // de capture, qui n'est pas un thread du runtime.
    runtime: tokio::runtime::Handle,
    cancel: CancellationToken,
}

impl CaptureSupervisor {
    /// Construit le superviseur (injection des dépendances par le constructeur).
    ///
    /// La demande est obtenue par `hub.demand()`.
    pub fn new(
        factory: Box<dyn FrameSourceFactory>,
        hub: FrameHub,
        settings: SupervisorSettings,
        runtime: tokio::runtime::Handle,
        cancel: CancellationToken,
    ) -> Self;

    /// Récepteur de l'état de la source (pour `/health`, les logs et `main`).
    pub fn status(&self) -> watch::Receiver<SourceStatus>;

    /// Démarre la boucle dans le thread `camstream-capture`. Un gardien RAII
    /// (`PanicGuard`) publie `Failed` si le thread panique.
    pub fn spawn(self) -> std::io::Result<CaptureHandle>;
}

/// Poignée du thread de capture.
pub struct CaptureHandle {
    thread: std::thread::JoinHandle<Result<(), CaptureError>>,
}

impl CaptureHandle {
    /// Vrai si le thread est terminé.
    pub fn is_finished(&self) -> bool;
    /// Attend la fin du thread (bloquant : via `spawn_blocking` depuis du code async).
    ///
    /// Renvoie l'erreur fatale ou la panique ayant provoqué l'arrêt de la capture.
    pub fn join(self) -> Result<(), CaptureThreadError>;
}

/// Fin anormale du thread de capture.
#[derive(Debug, thiserror::Error)]
pub enum CaptureThreadError {
    /// La capture s'est arrêtée sur une erreur non récupérable.
    #[error("capture stopped on a fatal error")]
    Fatal(#[source] CaptureError),
    /// Le thread de capture a paniqué (message de la panique).
    #[error("capture thread panicked: {0}")]
    Panicked(String),
}
```

Boucle du superviseur (pseudo-code de `stream/supervisor.rs`, détail dans le § 7) :

```text
statut = Starting
sonde : source = factory.create()
    Fatal  -> statut Failed, fin du thread avec l'erreur
    Reopen -> abonnés présents ? tentative = 1, statut Reconnecting : warn, tentative = 0
    Ok     -> abonnés présents ? garder la source (décision § 7.1) : drop(source)
boucle :
    source en attente ? -> boucle de lecture
    acquisition :
        tentative == 0 : si demande == 0 { statut Idle ; attendre(premier abonné | jeton) }
                         statut Starting ; création immédiate
        tentative >  0 : attendre(backoff.delay(tentative) | plus d'abonné | jeton)
                         plus d'abonné -> tentative = 0, retour à l'acquisition (Idle)
        create() : Ok -> boucle de lecture ; Fatal -> Failed, fin
                   Reopen -> demande > 0 ? tentative += 1, statut Reconnecting : tentative = 0
    boucle de lecture :
        demande == 0 : armer l'échéance de grâce (si pas déjà fait) ; échéance dépassée
                       -> drop(source), tentative = 0, retour à l'acquisition (Idle)
        demande > 0  : désarmer l'échéance
        next_frame() -> publish ; tentative = 0 ; statut Streaming à la première trame
        erreur Skip -> ignorer, corrompues += 1 ; corrompues >= max_corrupted_frames
                       -> Reopen avec CorruptedStream (corrompues = 0 à chaque trame valide) ;
        Reopen -> drop(source), comme un échec de create() ;
        Fatal -> drop(source), Failed, fin
jeton annulé à tout moment -> drop(source), statut Stopped, fin
panique à tout moment -> PanicGuard : statut Failed (« capture thread panicked »), fin du thread
```

Pendant la lecture, la demande est lue sans attente (`subscriber_count()`) entre deux trames ;
l'échéance de grâce est donc vérifiée au rythme des trames (≤ `read_timeout`), précision
largement suffisante pour un délai de 10 s.

Remarques d'implémentation (API réelles de `tokio` / `std`) :

- `broadcast::channel(n)` panique si `n == 0` (d'où `HubCapacity`) et **arrondit `n` à la
  puissance de deux supérieure** : une capacité de 5 conserve en réalité 8 trames.
- `broadcast::Sender::send` renvoie `Err` s'il n'y a aucun abonné : `publish` fait
  `send(frame).unwrap_or(0)`. `broadcast::Receiver::recv` est sûr à l'annulation
  (*cancel-safe*), donc utilisable dans `tokio::select!`.
- `watch::Sender::send` échoue **sans mémoriser la valeur** quand aucun récepteur n'existe :
  le superviseur doit utiliser `send_replace` (ou `send_modify`) pour que `/health` lise
  toujours l'état courant ; de même, le compteur de demande est modifié par `send_modify`,
  qui s'applique sans condition.
- `Handle::block_on` panique s'il est appelé **depuis** un contexte asynchrone ; il est
  valide ici car le thread `camstream-capture` est un thread OS ordinaire. Les minuteries
  (`tokio::time::sleep`) attendues ainsi utilisent le pilote de temps du runtime, ce qui
  impose deux précautions documentées par tokio :
  - sur un runtime **`current_thread`**, `Handle::block_on` ne fait pas avancer les pilotes
    d'E/S et de temps : minuteries et réveils ne fonctionnent que si un autre thread est en
    train d'exécuter `Runtime::block_on`. `#[tokio::main]` est multi-thread, mais
    `#[tokio::test]` est `current_thread` par défaut : les tests du superviseur doivent
    utiliser `#[tokio::test(flavor = "multi_thread")]` et ne jamais bloquer le thread de test
    (pas de `CaptureHandle::join` synchrone dans le test) ;
  - si le runtime est arrêté pendant qu'une minuterie est attendue via `Handle::block_on`,
    celle-ci **panique**. Cas possible si le join borné du thread de capture expire et que
    `main` se termine : sans conséquence (le processus sort), mais à ne pas confondre avec un
    défaut dans les logs.
- `watch::Receiver::wait_for(f)` renvoie un `watch::Ref`, c'est-à-dire un **verrou de
  lecture** (non `Send`) : le relâcher immédiatement (`.map(|_| ())`), ne jamais le garder à
  travers un `.await`. Il examine la valeur courante avant d'attendre, même si l'émetteur est
  déjà détruit : un `Failed` publié juste avant la fin du thread est donc bien vu. En revanche,
  si le thread se termine **sans** publier `Failed`, `wait_for` renvoie `Err(RecvError)` :
  `app` traite ce cas comme une fin anormale de la capture (code 1). En pratique, une panique
  publie tout de même `Failed` grâce au `PanicGuard` ; l'`Err` reste traité par défense en
  profondeur.
- `watch::Sender<T>` est `Clone` (vérifié dans tokio 1.54) : l'`Arc` autour du compteur de demande est
  donc facultatif ; un clone du `Sender` dans chaque `FrameSubscriber` suffit.
- `std::thread::JoinHandle::join` est **bloquant et sans délai maximal** : `CaptureHandle::join`
  ne doit pas être appelé directement depuis une tâche async. `app` l'appelle via
  `tokio::task::spawn_blocking`, enveloppé dans `tokio::time::timeout(shutdown_timeout, …)`.
  `std::thread::JoinHandle::join` renvoie `Err(Box<dyn Any + Send>)` si le thread a paniqué :
  `CaptureHandle::join` le traduit en `CaptureThreadError::Panicked(message)`. Les paniques des
  `Drop` de `v4l` (`STREAMOFF` autre que `ENODEV`, `munmap`, `close`) sont, elles, contenues
  dans l'adaptateur (`Released<T>`, § 3.5) et n'atteignent pas le superviseur.

### 3.5 `capture` — adaptateurs

```rust
//! Adaptateurs de source : webcam V4L2, mire synthétique et fabrique.

/// Fabrique concrète choisissant l'adaptateur selon `CaptureSettings::kind`.
///
/// Implémente le pattern **Factory** : seul point du code qui connaît les types
/// concrets de source.
pub struct SourceFactory {
    settings: CaptureSettings,
}

impl FrameSourceFactory for SourceFactory {
    /// Ouvre, configure et démarre la source demandée.
    fn create(&self) -> Result<Box<dyn FrameSource>, CaptureError>;
}

/// Source synthétique : rejoue des images JPEG embarquées à la cadence demandée.
///
/// Aucun encodage à l'exécution (images pré-encodées via `include_bytes!`) :
/// utilisable sur le Pi pour valider le déploiement sans webcam, et en CI.
/// Choisie en `CAMSTREAM_FORMAT=auto` ou `mjpeg`.
pub struct SyntheticSource { /* images, cadence (Pacer), séquence */ }

impl FrameSource for SyntheticSource { /* ... */ }

/// Mire brute (Bayer GRBG ou YUYV) négociée sur une table de capacités simulée
/// (en Bayer : celle de la caméra de l'utilisateur) puis convertie par la même chaîne
/// que la webcam. Choisie en `CAMSTREAM_FORMAT=bayer` ou `yuyv`.
pub struct SyntheticRawSource { /* tampons scène/brut réutilisés, Box<dyn FrameEncoder> */ }

impl SyntheticRawSource {
    pub fn open(settings: &CaptureSettings) -> Result<Self, CaptureError>;
}
```

```rust
//! Négociation format / résolution / cadence sur les capacités énumérées (ADR 0008).

/// Code FourCC V4L2 (**Newtype**) ; `pixel_format()` : `MJPG`/`JPEG` → Mjpeg, `YUYV`,
/// `BA81`/`GBRG`/`GRBG`/`RGGB` → Bayer8, autres → None (« unsupported »).
pub struct FourCc([u8; 4]);

/// Tailles proposées : `Discrete(Resolution)` ou `Stepwise { min, max, step_width, step_height }`.
pub enum SizeRange { /* ... */ }
/// Cadences proposées : `Discrete(FrameInterval)` ou `Stepwise { min, max }`.
pub enum IntervalRange { /* ... */ }

/// Port d'énumération (**Strategy** ; **Adapter** côté V4L2).
pub trait CapabilityQuery {
    fn formats(&self) -> Result<Vec<FourCc>, CaptureError>;
    fn sizes(&self, fourcc: FourCc) -> Result<Vec<SizeRange>, CaptureError>;
    fn intervals(&self, fourcc: FourCc, size: Resolution)
        -> Result<Vec<IntervalRange>, CaptureError>;
}

/// Table en mémoire (tests, mire brute) ; `grbg_camera()` = caméra de l'utilisateur.
pub struct CapabilityTable { /* ... */ }

/// MJPEG, puis YUYV, puis BA81, GBRG, GRBG, RGGB (selon la préférence).
pub fn choose_format(offered: &[PixelFormat], preference: FormatPreference) -> Option<PixelFormat>;
/// Plus grande surface tenant dans la demande, sinon plus petite au-dessus.
pub fn choose_resolution(sizes: &[SizeRange], requested: Resolution) -> Option<Resolution>;
/// Cadence la plus proche, la plus basse en cas d'égalité.
pub fn choose_fps(intervals: &[IntervalRange], requested: Fps) -> Option<Fps>;

/// Énumère, journalise l'offre et le choix (`info`), renvoie le format à appliquer ;
/// `UnsupportedFormat { preference, offered }` si rien ne convient.
pub fn negotiate(query: &dyn CapabilityQuery, settings: &CaptureSettings)
    -> Result<Negotiated, CaptureError>;   // { fourcc, pixel_format, resolution, fps }
```

```rust
//! Transformation d'un tampon de capture en JPEG (ADR 0008).

/// Port interne (**Strategy**) appliqué par les sources dans `next_frame`.
pub trait FrameEncoder: Send {
    /// Trame tronquée ou invalide : `CaptureError::CorruptedFrame` (Skip).
    fn encode(&mut self, payload: &[u8]) -> Result<Bytes, CaptureError>;
    fn encoding(&self) -> FrameEncoding;
}

/// MJPEG : vérification SOI/EOI, bourrage retiré, copie dans un `Bytes`.
pub struct JpegPassthrough;

/// Géométrie validée d'une trame brute : format, dimensions, pas de ligne
/// (`bytesperline`, ou minimal) ; `min_payload()` = stride × (h − 1) + octets d'une ligne.
pub struct RawLayout { /* ... */ }

/// **Pipeline** brut → RGB (débayerisation bilinéaire ou YUYV) → balance des blancs
/// (Bayer) → `jpeg-encoder` ; tampon RGB réutilisé.
pub struct RawJpegEncoder { /* layout, qualité, GrayWorld, rgb: Vec<u8>, capacity_hint */ }

/// **Factory** : `JpegPassthrough` pour MJPEG, `RawJpegEncoder` sinon.
pub fn encoder_for(format: PixelFormat, resolution: Resolution, stride: Option<u32>,
    settings: EncodingSettings) -> Result<Box<dyn FrameEncoder>, CaptureError>;
```

```rust
//! Adaptateur V4L2 (feature Cargo « v4l2 »), encapsulant la crate `v4l`.

/// États du périphérique (**Typestate**) : un périphérique ne peut démarrer le
/// streaming qu'après avoir été configuré, vérifié à la compilation.
pub struct Opened;
/// Périphérique configuré avec un format négocié et sa stratégie de conversion.
pub struct Configured {
    negotiated: NegotiatedFormat,          // format, résolution, cadence appliqués
    encoder: Box<dyn FrameEncoder>,
}

/// Périphérique V4L2 dans l'état `S`.
///
/// Implémente les patterns **Adapter** (masque l'API `v4l`) et **Typestate**.
pub struct V4l2Device<S> {
    device: Released<v4l::Device>,   // Drop sous catch_unwind
    path: DevicePath,
    name: String,                    // carte (QUERYCAP), pour SourceDescription
    state: S,
}

impl V4l2Device<Opened> {
    /// Ouvre le périphérique ; traduit ENOENT/EACCES/EPERM/ENODEV en `CaptureError`
    /// typées ; vérifie `VIDEO_CAPTURE | STREAMING` (sinon `NotACaptureDevice`, fatale).
    pub fn open(path: &DevicePath) -> Result<Self, CaptureError>;

    /// Négocie sur les capacités énumérées (`DeviceCapabilities` + `negotiate`),
    /// applique `S_FMT` puis `S_PARM` (`ENOTTY` ou `EINVAL` tolérés), puis `encoder_for` avec le
    /// `bytesperline` du pilote.
    pub fn configure(self, settings: &CaptureSettings)
        -> Result<V4l2Device<Configured>, CaptureError>;
}

impl V4l2Device<Configured> {
    /// Alloue les tampons mmap et démarre le streaming ; consomme le périphérique.
    pub fn start_streaming(self, read_timeout: Duration) -> Result<V4l2Source, CaptureError>;
}

/// Source V4L2 en streaming ; arrête le flux et libère les tampons à la
/// destruction (**RAII**, via les `Drop` de `v4l`, sous `catch_unwind`).
pub struct V4l2Source {
    stream: Released<MmapStream<'static>>,   // détruit en premier (ordre des champs)
    _device: Released<v4l::Device>,
    path: DevicePath,
    description: SourceDescription,
    encoder: Box<dyn FrameEncoder>,
    sequence: SequenceNumber,
}

/// Adaptateur `CapabilityQuery` sur les ioctl `VIDIOC_ENUM_FMT`, `ENUM_FRAMESIZES`,
/// `ENUM_FRAMEINTERVALS` (sous `guarded` : `v4l` panique sur une description non UTF-8).
pub struct DeviceCapabilities<'a> { device: &'a v4l::Device, path: &'a DevicePath }

/// Ressource `v4l` détruite sous `catch_unwind` (**RAII**) : une panique d'un `Drop` de
/// `v4l` est journalisée au lieu d'arrêter le thread de capture.
pub(crate) struct Released<T> { value: Option<T>, what: &'static str }

/// Appel à `v4l` (ouverture, `query_caps`, `set_format`, `set_params`, allocation mmap,
/// lecture) sous `catch_unwind` : une panique devient `CaptureError::DriverFault` (§ 7.2).
pub(crate) fn guarded<T>(operation: &'static str,
    call: impl FnOnce() -> Result<T, CaptureError>) -> Result<T, CaptureError>;

/// Ouvre, configure et démarre une webcam (utilisé par `SourceFactory`).
pub fn open_source(settings: &CaptureSettings) -> Result<V4l2Source, CaptureError>;

impl FrameSource for V4l2Source {
    /// Tronque le tampon mmap à `bytesused` et le confie à l'encodeur **sans copie de
    /// l'image brute** : MJPEG copié dans un `Bytes` (seule copie de la chaîne), formats
    /// bruts convertis puis encodés en JPEG, dans le thread de capture.
    fn next_frame(&mut self) -> Result<Frame, CaptureError>;
    fn description(&self) -> SourceDescription;
}
```

> Constats sur `v4l` 0.14.0 (code source vérifié), à confirmer par le spike sur matériel.
> Leur prise en compte dans le code : troncature à `bytesused` puis vérification
> `SOI`/`EOI` et retrait du bourrage (`capture::jpeg::complete_jpeg_len`) ; trame marquée
> `V4L2_BUF_FLAG_ERROR` → `CorruptedFrame` ; délai de `poll` borné à `i32::MAX` ms ;
> `Timeout` → `Reopen` ; `Drop` sous `catch_unwind` (`Released<T>`) ; `STREAMON` envoyé par
> `v4l` à la première lecture (la latence de démarrage apparaît dans le premier
> `next_frame`).
>
>
> - **Pas d'auto-référence** : `MmapStream::with_buffers(&dev, Type::VideoCapture, n)` clone
>   l'`Arc<Handle>` du `Device` et ne l'emprunte pas ; le paramètre de durée de vie ne concerne
>   que les tampons mmap. `V4l2Source` peut donc stocker un `MmapStream<'static>` (qui est
>   `Send`) à côté de son `Device`.
> - **Délai de lecture** : `MmapStream::set_timeout(Duration)` existe ; `next()` fait un `poll`
>   puis renvoie `io::ErrorKind::TimedOut` à l'expiration.
> - **Taille utile** : `CaptureStream::next()` renvoie le tampon mmap **entier** ; il faut le
>   tronquer à `meta.bytesused` avant la copie dans `Bytes`, sinon chaque trame contient des
>   octets parasites et pèse la taille du tampon.
> - **Reprise après délai** : `next()` remet en file (`QBUF`) le tampon précédent *avant* le
>   `poll`. Après un `TimedOut`, l'appel suivant remet en file un tampon déjà en file
>   (`EINVAL` attendu). **Décision** : `Timeout` est classé `Reopen` (voir § 6). Un délai de
>   2 s à 15 i/s signifie une webcam figée, pour laquelle recréer la source est la bonne
>   réaction ; la reconnexion est de toute façon un chemin courant avec la capture à la
>   demande. Le contournement (réimplémenter la boucle `DQBUF`/`QBUF` ou corriger `v4l`) est
>   écarté : code bas niveau ou fork à maintenir pour un cas rare.
> - **`Drop`** : le `Drop` du flux panique si `STREAMOFF` échoue avec une erreur autre que
>   `ENODEV` (voir les remarques du § 3.4 sur `join`).
> - `Device::with_path` ouvre en `O_RDWR | O_NONBLOCK` ; le format se négocie par le trait
>   `v4l::video::Capture` (`enum_formats`, `set_format`, `set_params(&Parameters::with_fps(n))`),
>   le nom de la carte par `query_caps()?.card`.

### 3.6 `server` — adaptateur HTTP

```rust
//! Adaptateur HTTP (axum) : page d'accueil, flux MJPEG et santé.

/// Nombre maximal de clients de flux simultanés (**Newtype**, non nul ; `DEFAULT` = 10).
/// Défini dans `server/mjpeg.rs`, réexporté par `server`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MaxClients(NonZeroUsize);

/// Construit le serveur HTTP étape par étape.
///
/// Implémente le pattern **Builder** : paramètres obligatoires (adresse, hub,
/// état, jeton d'arrêt) vérifiés par `build`, paramètres optionnels avec défauts
/// (`MaxClients`, options TCP).
#[derive(Debug)]
pub struct ServerBuilder { /* champs optionnels */ }

impl ServerBuilder {
    /// Démarre la construction pour l'adresse d'écoute donnée.
    pub fn new(bind: SocketAddr) -> Self;
    /// Source des trames diffusées.
    pub fn hub(self, hub: FrameHub) -> Self;
    /// État de la capture exposé par `/health`.
    pub fn status(self, status: watch::Receiver<SourceStatus>) -> Self;
    /// Limite de clients simultanés (défaut : 10).
    pub fn max_clients(self, max: MaxClients) -> Self;
    /// Détection des clients disparus (défaut : keepalive 30 s, `TCP_USER_TIMEOUT` 30 s).
    pub fn tcp_options(self, options: TcpOptions) -> Self;
    /// Jeton déclenchant l'arrêt gracieux (fin des flux en cours).
    pub fn shutdown(self, token: CancellationToken) -> Self;
    /// Valide et construit le serveur.
    pub fn build(self) -> Result<Server, ServerError>;
}

/// Serveur HTTP prêt à démarrer.
pub struct Server { /* adresse, routeur, options TCP, jeton */ }

impl Server {
    /// Routeur axum, exposé pour les tests sans socket (`tower::ServiceExt::oneshot`).
    pub fn router(&self) -> axum::Router;
    /// Réserve l'adresse (erreur `Bind` immédiate si le port est occupé).
    pub async fn bind(self) -> Result<BoundServer, ServerError>;
    /// `bind` puis `serve`.
    pub async fn run(self) -> Result<(), ServerError>;
}

/// Serveur dont l'adresse est réservée : permet de connaître le port réel (port 0 en test)
/// avant de servir.
pub struct BoundServer { /* TcpListener, adresse effective, routeur, options, jeton */ }

impl BoundServer {
    pub fn local_addr(&self) -> SocketAddr;
    /// Sert jusqu'à l'annulation du jeton puis attend la fin des connexions (à borner
    /// par l'appelant).
    pub async fn serve(self) -> Result<(), ServerError>;
}

/// Limiteur de clients de flux : `MaxClients` permis.
///
/// `try_acquire_owned` réserve une place sans attente (échec → `503`) ; le
/// `OwnedSemaphorePermit` renvoyé est stocké dans l'état du corps MJPEG et libère la
/// place à sa destruction (**RAII**), même en cas de coupure brutale.
#[derive(Debug, Clone)]
struct ClientLimiter {
    semaphore: Arc<tokio::sync::Semaphore>,
    max: MaxClients,
}

impl ClientLimiter {
    /// Réserve une place ; `None` si la limite est atteinte.
    fn try_acquire(&self) -> Option<tokio::sync::OwnedSemaphorePermit>;
    /// Nombre de clients en cours (`max - available_permits()`), pour `/health`.
    fn active(&self) -> usize;
}

/// Options appliquées à chaque socket acceptée (via `socket2::SockRef`).
#[derive(Debug, Clone, Copy)]
pub struct TcpOptions {
    /// Inactivité avant la première sonde keepalive.
    pub keepalive_idle: Duration,
    /// Intervalle entre sondes keepalive.
    pub keepalive_interval: Duration,
    /// Nombre de sondes keepalive sans réponse avant fermeture (`TCP_KEEPCNT`).
    pub keepalive_retries: u32,
    /// Durée maximale de données non acquittées avant fermeture par le noyau
    /// (`TCP_USER_TIMEOUT`, Linux).
    pub user_timeout: Duration,
    /// `TCP_NODELAY` (défaut : vrai) : chaque partie MJPEG part sans attendre.
    pub nodelay: bool,
}

/// Représentation JSON de `/health` (DTO de l'adaptateur HTTP).
///
/// Découple le contrat JSON des types du cœur, qui restent sans `serde`.
#[derive(Debug, serde::Serialize)]
pub struct HealthReport {
    /// `HealthState::Ok` / `Failed`, sérialisé en `"ok"` ou `"failed"` ; le code
    /// HTTP en est déduit (pas de comparaison de chaînes).
    pub status: HealthState,
    /// État de la caméra (`state` : `starting`, `idle`, `streaming`, `reconnecting`,
    /// `failed`, `stopped`, plus les détails utiles).
    pub camera: CameraReport,
    /// Clients de flux connectés.
    pub clients: usize,
}

/// État de la caméra tel qu'exposé en JSON.
#[derive(Debug, serde::Serialize)]
pub struct CameraReport {
    /// Nom d'état stable en `snake_case`.
    pub state: &'static str,
    /// Paramètres négociés, présents en `streaming`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceReport>,
    /// Numéro de tentative, présent en `reconnecting`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attempt: Option<u32>,
    /// Dernière erreur, présente en `reconnecting` et `failed`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// DTO de `SourceDescription` (nom, format natif, `"640x480"`, cadence, encodage).
#[derive(Debug, serde::Serialize)]
pub struct SourceReport { pub name: String,
                          pub pixel_format: &'static str,   // MJPEG, YUYV, BA81, GBRG, GRBG, RGGB
                          pub resolution: String, pub fps: u32,
                          pub fps_origin: &'static str,     // "confirmed" ou "requested"
                          pub encoding: &'static str,       // "native" ou "software"
                          #[serde(skip_serializing_if = "Option::is_none")]
                          pub jpeg_quality: Option<u8> }    // en "software"

/// Correspondance explicite cœur → JSON : renommer une variante du cœur ne change
/// pas le contrat JSON sans modification visible ici.
impl From<&SourceStatus> for CameraReport { /* ... */ }

impl HealthReport {
    pub fn new(status: &SourceStatus, clients: usize) -> Self;
    /// 503 si `failed`, 200 sinon.
    pub fn http_status(&self) -> StatusCode;
}

/// Client de la sous-commande `camstream healthcheck` (bibliothèque standard, bloquant).
pub fn healthcheck_target(bind: IpAddr, port: u16) -> SocketAddr; // 0.0.0.0 -> 127.0.0.1, :: -> ::1
/// `timeout` borne la durée **totale** (connexion, envoi, lecture morceau par morceau
/// avec délai recalculé) : défaut 2 s, sous le `--timeout=3s` du `HEALTHCHECK` Docker.
pub fn check(addr: SocketAddr, timeout: Duration) -> Result<(), HealthcheckError>;

/// Échec de la sonde : `Connect`, `Io`, `InvalidResponse`, `Unhealthy(code)`.
pub enum HealthcheckError { /* ... */ }

/// Erreurs du serveur HTTP.
#[derive(Debug, thiserror::Error)]
pub enum ServerError {
    /// Paramètre obligatoire absent du builder.
    #[error("missing server parameter: {0}")]
    MissingParameter(&'static str),
    /// Impossible d'écouter sur l'adresse (port occupé, droits).
    #[error("cannot bind {addr}")]
    Bind { addr: SocketAddr, #[source] source: std::io::Error },
    /// Erreur fatale pendant le service.
    #[error("HTTP server error")]
    Serve(#[source] std::io::Error),
}
```

Routes :

| Route | Réponse |
|---|---|
| `GET /` | Page HTML minimale (`<img src="/stream.mjpg">`, texte « Démarrage de la caméra… » jusqu'à la première image), **sans script ni style en ligne** (CSP) |
| `GET /camstream.js` | Script de la page (`text/javascript`) : masque l'attente, relance le flux si la connexion tombe |
| `GET /camstream.css` | Style de la page (`text/css`) |
| `GET /favicon.svg` | Icône de l'onglet (`image/svg+xml`, `Cache-Control: no-cache`), embarquée depuis `assets/logo/camstream-icon.svg` |
| `GET /logo.svg` | Logo en tête de page (`image/svg+xml`, `no-cache`), embarqué depuis `assets/logo/camstream-logo-dark.svg` (sans `<style>` interne, bloqué par la CSP) |
| `GET /stream.mjpg` | `200`, `multipart/x-mixed-replace; boundary=frame`, `Cache-Control: no-cache, no-store, must-revalidate`, corps infini ; `503` (avec `Retry-After: 5`) si `MaxClients` atteint |
| `GET /health` | JSON `HealthReport`, ex. `{"status":"ok","camera":{"state":"idle"},"clients":0}` ; `200` dans tous les états sauf `failed` → `503` |
| `GET /light`, `PUT /light` | Seulement si l'éclairage est activé (sinon `404`). JSON `{"on":false}` ; `503` avec `error` si la dernière commande a échoué. `PUT` : corps JSON `{"on":true}`, 256 octets au plus |
| autre | `404` ; méthode non prévue sur une route connue : `405` (seule `/light` accepte autre chose que `GET`/`HEAD`) |

En-têtes de sécurité ajoutés à **toutes** les réponses, `404`/`405`/`503` compris
(`server::security::add_security_headers`, couche `map_response` posée après le routage ;
un en-tête déjà défini par un handler n'est pas écrasé) :

| En-tête | Valeur | Rôle |
|---|---|---|
| `X-Content-Type-Options` | `nosniff` | Jamais d'interprétation selon un type deviné (d'où les types MIME exacts du script et du style) |
| `Content-Security-Policy` | `default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'` | Seuls le script, le style, le flux et les requêtes `/light` de même origine sont permis ; aucun code en ligne, aucun cadre |
| `X-Frame-Options` | `DENY` | `frame-ancestors` pour les navigateurs anciens |
| `Referrer-Policy` | `no-referrer` | L'adresse du Pi ne fuit pas vers un site tiers |

Un script en ligne autorisé par empreinte (`'sha256-…'`) a été écarté : l'empreinte serait à
recalculer à chaque modification de la page, sans outil dans le projet pour le vérifier ; deux
petits fichiers servis par le binaire (`include_str!`) sont plus simples et testables.

Format d'une partie MJPEG (deux `Bytes` émis successivement, sans copie du JPEG) :

```text
\r\n--frame\r\n
Content-Type: image/jpeg\r\n
Content-Length: <taille>\r\n
\r\n
<octets JPEG>
```

Le `\r\n` qui suit les octets JPEG est placé **en tête** de l'en-tête de la partie suivante :
selon la RFC 2046, ce CRLF fait partie du délimiteur (`CRLF--frame`). On n'émet ainsi que deux
morceaux par trame (en-tête construit, puis le `Bytes` partagé) au lieu de trois ; le CRLF
initial de la toute première partie est un préambule vide, ignoré par les navigateurs.

Le corps est construit avec `axum::body::Body::from_stream`, qui exige un flux
`Send + 'static` dont l'erreur implémente `Into<BoxError>` : l'état du flux possède le
`FrameSubscriber`, le permis `OwnedSemaphorePermit` et un clone du `CancellationToken`
(attente via `cancelled_owned()` ou clone par itération, `cancelled()` empruntant le jeton).

Ordre dans le handler `/stream.mjpg` : (1) `try_acquire` du permis, sinon `503` ;
(2) `hub.subscribe()` — la demande devient visible et réveille le superviseur ;
(3) réponse `200` immédiate avec les en-têtes multipart ; (4) les parties suivent dès que la
webcam produit ([ADR 0006](adr/0006-capture-a-la-demande.md)). Le handler n'attend jamais la
première trame.

Options TCP : `axum::serve` accepte un `Listener` ; les options sont appliquées à chaque
connexion acceptée par `axum::serve::ListenerExt::tap_io` (vérifié dans axum 0.8.9 :
`fn tap_io<F>(self, tap_fn: F) -> TapIo<Self, F> where F: FnMut(&mut Self::Io) + Send + 'static`,
appelé sur le **listener**, pas sur `Serve`) :

```rust
use axum::serve::ListenerExt;

let listener = tokio::net::TcpListener::bind(addr).await?.tap_io(move |stream| {
    // Erreur non fatale : la connexion reste servie sans les options.
    if let Err(err) = net::apply_tcp_options(socket2::SockRef::from(&*stream), &options) {
        tracing::debug!(%err, "cannot set TCP options on accepted connection");
    }
});
axum::serve(listener, router).with_graceful_shutdown(token.cancelled_owned()).await
```

Avec `socket2` 0.6 : `SockRef::set_tcp_keepalive(&TcpKeepalive::new().with_time(..)
.with_interval(..).with_retries(..))` et `SockRef::set_tcp_user_timeout(Some(..))`.
`with_retries` et `set_tcp_user_timeout` n'existent qu'avec la feature **`all`** de `socket2`
(et, pour le second, sous Linux/Android/Fuchsia), ce qui convient à la cible ; le code les
conditionne à `target_os = "linux"`/`"android"`. `TCP_NODELAY` est appliqué au même endroit
(`TcpOptions::nodelay`) pour réduire la latence des parties.

### 3.7 `config`

```rust
//! Configuration : arguments de ligne de commande et variables d'environnement.

/// Configuration complète et validée de l'application.
///
/// Construite une seule fois au démarrage puis découpée et injectée dans chaque
/// composant : aucun composant ne lit l'environnement lui-même.
#[derive(Debug, Clone)]
pub struct AppConfig {
    /// Paramètres de la source vidéo.
    pub capture: CaptureSettings,
    /// Adresse d'écoute HTTP.
    pub bind: SocketAddr,
    /// Limite de clients simultanés.
    pub max_clients: NonZeroUsize,
    /// Capacité du tampon de diffusion.
    pub hub_capacity: NonZeroUsize,
    /// Première attente avant reconnexion de la webcam.
    pub reconnect_initial: Duration,
    /// Attente maximale entre deux tentatives de reconnexion.
    pub reconnect_max: Duration,
    /// Délai de grâce avant d'éteindre la webcam sans client (capture à la demande).
    pub idle_timeout: Duration,
    /// Délai maximal accordé à l'arrêt gracieux.
    pub shutdown_timeout: Duration,
}

/// Ce que l'invocation demande de faire.
pub enum Command {
    /// Démarrer le serveur de diffusion.
    Serve(AppConfig),
    /// `camstream healthcheck` : interroger `/health` de l'instance locale.
    Healthcheck(HealthcheckConfig),
}

impl Command {
    /// Lit la CLI et l'environnement (`CAMSTREAM_*`), applique les défauts, valide.
    pub fn load() -> Result<Self, ConfigError>;
    /// Variante testable à partir d'arguments explicites.
    pub fn try_parse_from<I, T>(args: I) -> Result<Self, ConfigError>
    where
        I: IntoIterator<Item = T>,
        T: Into<std::ffi::OsString> + Clone;
}

/// Paramètres de la sous-commande `healthcheck` (`--bind`/`--port` sont des options
/// globales, partagées avec le serveur ; `--timeout-ms`, défaut 2000).
pub struct HealthcheckConfig {
    pub bind: SocketAddr,
    pub timeout: Duration,
}

/// Erreurs de configuration.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// Argument ou variable mal formé (message de clap).
    #[error(transparent)]
    Parse(#[from] clap::Error),
    /// Combinaison de valeurs incohérente.
    #[error("invalid configuration: {0}")]
    Invalid(String),
}
```

`config` ne dépend que de `domain` (newtypes) : il ne connaît ni `FrameHub` ni axum. Comme
`domain` ne doit pas dépendre de `clap`, `config/cli.rs` déclare des enums miroirs
(`SourceArg`, `FormatArg`, `clap::ValueEnum`) convertis par `From` ; `Resolution` est analysée
par son `FromStr`. Les commentaires `///` des options sont en français (règle du projet) et
le texte d'aide, technique, est donné en anglais par l'attribut `help`. Validation
(`ConfigError::Invalid`, code de sortie 2) : délai de lecture
supérieur à l'intervalle entre images **et strictement inférieur au délai d'arrêt**
(`--read-timeout-ms` < `--shutdown-timeout-ms`, § 5.4), `--hub-capacity` ≤ 64,
`--max-clients` ≤ 1000, `--reconnect-max-ms` ≥ `--reconnect-initial-ms`.
`--max-corrupted-frames` (`CAMSTREAM_MAX_CORRUPTED_FRAMES`, défaut 30, ≥ 1) règle le seuil de
trames invalides consécutives. `--format` accepte `auto`, `mjpeg`, `yuyv`, `bayer` ;
`--jpeg-quality` (`CAMSTREAM_JPEG_QUALITY`, 1 à 100, défaut 80) et `--white-balance`
(`CAMSTREAM_WHITE_BALANCE`, `gray-world` ou `off`) forment `CaptureSettings::encoding`
(ADR 0008). À noter : `try_parse_from` lit quand même les variables
`CAMSTREAM_*` du processus (feature `env`) ; les tests de configuration vérifient qu'aucune
n'est définie. C'est
`app` qui convertit `AppConfig` en `HubCapacity`, `SupervisorSettings`, `MaxClients`.
L'adresse d'écoute par défaut est `127.0.0.1:8080` ; l'image Docker fixe
`CAMSTREAM_BIND=0.0.0.0` ([ADR 0007](adr/0007-securite-reseau-local-v1.md)). La liste des
variables et leurs défauts figure dans [deploiement.md](deploiement.md#5-variables-denvironnement).

### 3.8 `app` — racine de composition

```rust
//! Racine de composition : câble le hub, le superviseur de capture et le serveur.

/// Issue du cycle de vie, traduite en code de sortie par `main` (0 si `Stopped`, 1 sinon).
pub enum Outcome { Stopped, CaptureFailed, ServerFailed }

/// Application non démarrée ; la fabrique est injectée (réelle ou scriptée en test).
pub struct App { /* AppConfig, Box<dyn FrameSourceFactory> */ }

impl App {
    pub fn new(config: AppConfig) -> Self;                       // SourceFactory
    pub fn with_factory(config: AppConfig, factory: Box<dyn FrameSourceFactory>) -> Self;
    /// Crée hub, superviseur (jeton enfant) et serveur (jeton enfant), réserve le port.
    /// Refuse un runtime `current_thread` (minuteries de `Handle::block_on`).
    pub async fn bind(self) -> anyhow::Result<BoundApp>;
}

pub struct BoundApp { /* BoundServer, CaptureSupervisor, StatusReceiver, jeton racine */ }

impl BoundApp {
    pub fn local_addr(&self) -> SocketAddr;
    pub fn status(&self) -> StatusReceiver;
    /// Lance la capture et le serveur ; `select!` sur `shutdown` (signal), `Failed` ou
    /// canal d'état fermé (fin anormale de la capture), fin du serveur ; puis annule le
    /// jeton racine et attend serveur, capture et éclairage en parallèle, jusqu'à `shutdown_timeout`.
    pub async fn run(self, shutdown: impl Future<Output = ()>) -> anyhow::Result<Outcome>;
}
```

`main.rs` installe les gestionnaires `SIGTERM`/`SIGINT` (`tokio::signal::unix`) et passe le futur
correspondant à `run` ; les tests passent un `CancellationToken::cancelled_owned()`. Après
`run`, `main` détruit le runtime avec `shutdown_timeout(500 ms)` : une tâche bloquante restante
(join de la capture expiré) ne peut pas empêcher le processus de quitter.

## 4. Diagramme de classes

```mermaid
classDiagram
    direction LR

    class FrameSource {
        <<interface>>
        +next_frame() Result~Frame~
        +description() SourceDescription
    }
    class FrameSourceFactory {
        <<interface>>
        +create() Result~BoxFrameSource~
    }
    class Frame {
        -data Bytes
        -resolution Resolution
        -sequence SequenceNumber
        -captured_at Instant
        +data() Bytes
    }
    class CaptureError {
        <<enumeration>>
        DeviceNotFound
        Disconnected
        PermissionDenied
        UnsupportedFormat
        NotACaptureDevice
        SourceNotAvailable
        Timeout
        CorruptedFrame
        CorruptedStream
        DriverFault
        Io
        +recovery() Recovery
    }
    class FrameHub {
        -sender broadcast_Sender
        -demand watch_Sender
        +new(capacity) FrameHub
        +publish(frame) usize
        +subscribe() FrameSubscriber
        +subscriber_count() usize
        +demand() DemandReceiver
    }
    class FrameSubscriber {
        -receiver broadcast_Receiver
        -demand watch_Sender
        -skipped u64
        +next_frame() Option~Frame~
        +skipped_frames() u64
        +drop()
    }
    class DemandReceiver {
        -receiver watch_Receiver
        +subscriber_count() usize
        +wait_for_subscribers()
        +wait_for_no_subscribers()
    }
    class CaptureSupervisor {
        -factory BoxFrameSourceFactory
        -hub FrameHub
        -demand DemandReceiver
        -settings SupervisorSettings
        -runtime Handle
        -cancel CancellationToken
        +status() watch_Receiver
        +spawn() CaptureHandle
    }
    class SupervisorSettings {
        +backoff BackoffPolicy
        +idle_timeout Duration
    }
    class SourceStatus {
        <<enumeration>>
        Starting
        Idle
        Streaming
        Reconnecting
        Failed
        Stopped
    }
    class SourceFactory {
        -settings CaptureSettings
        +create() Result~BoxFrameSource~
    }
    class V4l2Source {
        +next_frame() Result~Frame~
    }
    class SyntheticSource {
        +next_frame() Result~Frame~
    }
    class V4l2Device~S~ {
        -device v4l_Device
        -state S
        +configure(settings) V4l2Device~Configured~
    }
    class SyntheticRawSource {
        -encoder BoxFrameEncoder
        +open(settings) Result
        +next_frame() Result~Frame~
    }
    class CapabilityQuery {
        <<interface>>
        +formats() Result~VecFourCc~
        +sizes(fourcc) Result~VecSizeRange~
        +intervals(fourcc, size) Result~VecIntervalRange~
    }
    class DeviceCapabilities {
        -device v4l_Device
    }
    class CapabilityTable {
        +grbg_camera() CapabilityTable
    }
    class Negotiation {
        <<module>>
        +negotiate(query, settings) Result~Negotiated~
        +choose_format()
        +choose_resolution()
        +choose_fps()
    }
    class FrameEncoder {
        <<interface>>
        +encode(payload) Result~Bytes~
        +encoding() FrameEncoding
    }
    class JpegPassthrough
    class RawJpegEncoder {
        -layout RawLayout
        -rgb Vec_u8
        -balance Option~GrayWorld~
    }
    class Server {
        +router() Router
        +bind() BoundServer
        +run() Result
    }
    class BoundServer {
        +local_addr() SocketAddr
        +serve() Result
    }
    class CaptureHandle {
        +is_finished() bool
        +join() Result
    }
    class App {
        +new(config) App
        +with_factory(config, factory) App
        +bind() BoundApp
    }
    class BoundApp {
        +local_addr() SocketAddr
        +run(shutdown) Outcome
    }
    class ServerBuilder {
        +new(bind) ServerBuilder
        +hub(hub) ServerBuilder
        +status(rx) ServerBuilder
        +max_clients(max) ServerBuilder
        +tcp_options(options) ServerBuilder
        +shutdown(token) ServerBuilder
        +build() Result~Server~
    }
    class ClientLimiter {
        -semaphore ArcSemaphore
        +try_acquire() Option~OwnedSemaphorePermit~
        +active() usize
    }
    class HealthReport {
        <<DTO serde>>
        +status HealthState
        +camera CameraReport
        +clients usize
    }

    FrameSource <|.. V4l2Source : implémente
    FrameSource <|.. SyntheticSource : implémente
    FrameSource <|.. SyntheticRawSource : implémente
    CapabilityQuery <|.. DeviceCapabilities : implémente
    CapabilityQuery <|.. CapabilityTable : implémente
    FrameEncoder <|.. JpegPassthrough : implémente
    FrameEncoder <|.. RawJpegEncoder : implémente
    V4l2Device ..> Negotiation : configure
    Negotiation ..> CapabilityQuery : interroge
    V4l2Source o-- FrameEncoder : applique
    SyntheticRawSource o-- FrameEncoder : applique
    SyntheticRawSource ..> CapabilityTable : négocie
    SourceFactory ..> SyntheticRawSource : crée
    FrameSourceFactory <|.. SourceFactory : implémente
    SourceFactory ..> V4l2Device : crée
    V4l2Device ..> V4l2Source : start_streaming
    SourceFactory ..> SyntheticSource : crée
    CaptureSupervisor o-- FrameSourceFactory
    CaptureSupervisor --> FrameHub : publie
    CaptureSupervisor --> SourceStatus : publie
    CaptureSupervisor --> DemandReceiver : observe
    CaptureSupervisor *-- SupervisorSettings
    FrameHub ..> DemandReceiver : crée
    CaptureSupervisor ..> FrameSource : utilise
    FrameSource ..> Frame : produit
    FrameSource ..> CaptureError : échoue avec
    FrameHub ..> FrameSubscriber : crée
    FrameSubscriber ..> Frame : reçoit
    ServerBuilder ..> Server : construit
    Server --> FrameHub : s'abonne
    Server --> SourceStatus : lit
    Server *-- ClientLimiter
    Server ..> HealthReport : sérialise
    HealthReport ..> SourceStatus : From
    Server ..> BoundServer : bind
    CaptureSupervisor ..> CaptureHandle : spawn
    App ..> BoundApp : bind
    BoundApp *-- BoundServer
    BoundApp *-- CaptureSupervisor
```

## 5. Flux de données et séquences

### 5.1 Chemin d'une trame (copies minimales)

```mermaid
flowchart LR
    K["Tampon mmap du pilote<br/>(noyau)"] -->|"1 copie vers Bytes"| F["Frame<br/>(Bytes partagé)"]
    F -->|"clone Arc, 0 copie"| H[("FrameHub<br/>broadcast")]
    H -->|"clone Arc"| S1["FrameSubscriber 1"]
    H -->|"clone Arc"| S2["FrameSubscriber N"]
    S1 -->|"en-tête de partie + Bytes"| T1["Socket TCP client 1"]
    S2 -->|"en-tête de partie + Bytes"| T2["Socket TCP client N"]
```

La seule copie de l'image a lieu à la sortie du tampon mmap (qui doit être rendu au pilote
pour être réutilisé). Avec un format brut, cette copie est remplacée par la conversion : le
tampon mmap est **lu sur place** puis encodé, et le JPEG produit devient le `Bytes` de la
trame sans copie supplémentaire.

```mermaid
flowchart LR
    K["Tampon mmap du pilote<br/>GRBG 324x240<br/>(lu sur place)"] -->|"bytesused vérifié<br/>sinon CorruptedFrame"| D["Débayerisation bilinéaire<br/>vers tampon RGB réutilisé"]
    Y["Tampon mmap YUYV"] -->|"bytesused vérifié"| C["YUYV vers RGB<br/>BT.601 entier"]
    C --> E
    D --> W["Balance des blancs<br/>monde gris (Bayer)"]
    W --> E["jpeg-encoder<br/>qualité CAMSTREAM_JPEG_QUALITY"]
    E -->|"Vec du JPEG, 0 copie"| F["Frame<br/>(Bytes partagé)"]
    F --> H[("FrameHub")]
    subgraph Thread["Thread camstream-capture (jamais le runtime tokio)"]
        K
        Y
        D
        C
        W
        E
    end
```

### 5.2 Démarrage

```mermaid
sequenceDiagram
    autonumber
    participant Main as main.rs
    participant Cfg as Command
    participant App as App / BoundApp
    participant Sup as CaptureSupervisor
    participant Srv as Server
    Main->>Cfg: load() depuis CLI et CAMSTREAM_*
    Cfg-->>Main: Command::Serve(AppConfig) validée
    Main->>Main: init tracing, runtime multi-thread, gestionnaires SIGTERM et SIGINT
    Main->>App: App::new(config).bind()
    App->>App: créer FrameHub, SourceFactory, jeton racine
    App->>Sup: new(factory, hub, settings, Handle, jeton enfant)
    App->>Srv: ServerBuilder ... build() puis bind(), port occupé = erreur, code 1
    Main->>App: run(signal)
    App->>Sup: spawn() dans le thread camstream-capture
    App->>Srv: serve() dans une tâche tokio
    Sup->>Sup: sonde, créer la source puis la détruire sauf abonnés présents
    alt erreur Fatal
        Sup-->>App: statut Failed
        App->>App: annuler le jeton racine, Outcome CaptureFailed, code 1
    else sonde réussie ou webcam absente
        Sup-->>App: statut Idle
    end
    App->>App: select sur signal, statut Failed ou canal fermé, fin du serveur
```

Le `select!` de `BoundApp::run` est le **seul** endroit qui décide de l'arrêt global : sur
`Failed` (observé par `status.wait_for`) ou sur la fermeture du canal d'état sans `Failed`
(fin anormale du thread), il annule le jeton racine puis suit la séquence du § 5.4 et renvoie
`Outcome::CaptureFailed`, que `main` traduit en code 1
([ADR 0004](adr/0004-distribution-des-trames-et-concurrence.md), décision 5).

### 5.3 Connexion d'un client et streaming

```mermaid
sequenceDiagram
    autonumber
    participant B as Navigateur
    participant R as Routeur axum
    participant M as Handler MJPEG
    participant H as FrameHub
    participant S as CaptureSupervisor
    participant V as V4l2Source

    B->>R: GET /
    R-->>B: 200 page HTML avec img src=/stream.mjpg
    B->>R: GET /stream.mjpg
    R->>M: requête
    M->>M: try_acquire_owned sur le Semaphore
    alt limite MaxClients atteinte
        M-->>B: 503 Service Unavailable
    else place disponible
        M->>H: subscribe()
        H-->>M: FrameSubscriber
        M-->>B: 200 multipart/x-mixed-replace, corps en streaming
        loop chaque trame
            S->>V: next_frame() bloquant
            V-->>S: Frame JPEG
            S->>H: publish(frame) sans attente
            H-->>M: next_frame() renvoie la trame
            M-->>B: en-tête de partie puis octets JPEG
        end
        opt client lent
            H-->>M: Lagged(n) interne
            M->>M: compter n trames sautées et continuer
        end
        B-xM: fermeture de l'onglet
        M->>M: destruction du flux, du FrameSubscriber et du permis
    end
```

### 5.4 Arrêt propre (`SIGTERM`)

```mermaid
sequenceDiagram
    autonumber
    participant D as Docker
    participant Main as main.rs
    participant T as CancellationToken
    participant Srv as Server axum
    participant C as Flux MJPEG clients
    participant Sup as Thread de capture
    D->>Main: SIGTERM
    Main->>T: cancel()
    par serveur
        T-->>Srv: arrêt gracieux, plus de nouvelles connexions
        T-->>C: chaque flux se termine proprement
        Srv-->>Main: run() terminé
    and capture
        T-->>Sup: is_cancelled() vrai après la lecture en cours
        Sup->>Sup: drop de la source donc STREAMOFF et libération du périphérique
        Sup-->>Main: thread terminé
    and éclairage, si activé
        Main->>Main: Command::Stop, LED éteintes, thread terminé
    end
    Main->>Main: attente du serveur, de la capture et de l'éclairage en parallèle, bornés par shutdown_timeout
    Main-->>D: exit 0
```

Point d'attention : les clones de `FrameHub` détenus par le serveur gardent l'émetteur
`broadcast` vivant ; un flux MJPEG ne se termine donc **pas** par `Closed`. Chaque flux doit
attendre `tokio::select!` sur `subscriber.next_frame()` **et** `token.cancelled()`, sans quoi
l'arrêt gracieux d'axum attendrait indéfiniment la fin des connexions longues.

Ce `select!` ne suffit pas toujours : si l'écriture vers un client est bloquée (fenêtre TCP
pleine, client disparu sans `RST`), hyper ne sonde plus le flux du corps et le jeton n'est
jamais observé. `app` borne donc l'attente du serveur par la même échéance que le join du
thread de capture (`tokio::time::timeout_at`), puis interrompt la tâche du serveur (`abort`)
si l'échéance est dépassée.
Les options `SO_KEEPALIVE` / `TCP_USER_TIMEOUT` (§ 3.6) réduisent ce cas en fonctionnement
normal : un client disparu est déconnecté par le noyau au bout d'environ 30 s.

Côté capture, le thread n'observe le jeton qu'**entre deux lectures** : une lecture en cours
peut durer jusqu'à `read_timeout`. La configuration impose donc
`read_timeout < shutdown_timeout` (code 2 sinon), pour qu'une webcam figée n'empêche pas le
join dans le délai. Si le join expire malgré tout (destruction de la source anormalement
lente), c'est journalisé en `warn` **sans changer l'issue** : un arrêt demandé reste un code 0.
Seule une panique du thread transforme l'issue en échec (§ 7.1).

### 5.5 Capture à la demande : premier client, rechargement, dernier départ

```mermaid
sequenceDiagram
    autonumber
    participant B as Navigateur
    participant M as Handler MJPEG
    participant H as FrameHub
    participant D as DemandReceiver
    participant S as CaptureSupervisor
    participant F as SourceFactory
    participant V as V4l2Source

    Note over S: statut Idle, webcam fermée
    S->>D: block_on wait_for_subscribers ou jeton
    B->>M: GET /stream.mjpg
    M->>M: permis du Semaphore
    M->>H: subscribe()
    H->>D: demande 0 vers 1
    M-->>B: 200 et en-têtes multipart, sans attendre
    D-->>S: réveil, au moins un abonné
    S->>F: create()
    F->>V: open, configure, start_streaming
    F-->>S: source prête, statut Streaming
    loop tant que la demande est non nulle
        S->>V: next_frame()
        V-->>S: Frame
        S->>H: publish(frame)
        H-->>M: trame
        M-->>B: partie JPEG
    end
    B-xM: rechargement de la page
    M->>H: drop du FrameSubscriber, demande 1 vers 0
    S->>S: demande nulle, échéance de grâce dans idle_timeout
    B->>M: nouveau GET /stream.mjpg avant l'échéance
    M->>H: subscribe(), demande 0 vers 1
    S->>S: échéance annulée, la webcam reste ouverte
    Note over B,M: première image immédiate
    B-xM: fermeture de l'onglet
    M->>H: drop, demande 1 vers 0
    S->>S: échéance atteinte sans nouvel abonné
    S->>V: drop donc STREAMOFF et fermeture
    Note over S: statut Idle
```

Latence du premier client : ouverture et première trame (≈ 0,3 à 1,5 s selon la webcam)
pendant lesquelles la connexion est ouverte mais sans image ; la page HTML affiche
« Démarrage de la caméra… » jusqu'au premier `onload` de l'image. Les spectateurs suivants,
et les rechargements dans le délai de grâce, ne subissent pas cette latence.

### 5.6 Ouverture et négociation du format (ADR 0008)

```mermaid
sequenceDiagram
    autonumber
    participant F as SourceFactory
    participant D as V4l2Device
    participant Q as DeviceCapabilities
    participant N as negotiate()
    participant P as Pilote V4L2
    participant E as encoder_for()
    F->>D: open(path) puis configure(settings)
    D->>N: negotiate(&DeviceCapabilities, settings)
    N->>Q: formats()
    Q->>P: VIDIOC_ENUM_FMT
    P-->>Q: GRBG
    N->>Q: sizes(GRBG)
    Q->>P: VIDIOC_ENUM_FRAMESIZES
    P-->>Q: 162x120, 324x240
    N->>N: log info camera formats detected
    N->>N: choose_format auto donne GRBG, choose_resolution 640x480 donne 324x240
    N->>Q: intervals(GRBG, 324x240)
    Q->>P: VIDIOC_ENUM_FRAMEINTERVALS
    P-->>Q: erreur, non pris en charge
    N->>N: cadence demandée 15 conservée, log info capture format selected
    alt aucun format ne correspond, par exemple CAMSTREAM_FORMAT=mjpeg
        N-->>D: UnsupportedFormat avec l'offre, fatale
    end
    N-->>D: Negotiated GRBG 324x240 15 fps
    D->>P: VIDIOC_S_FMT GRBG 324x240
    P-->>D: format appliqué, bytesperline
    D->>P: VIDIOC_S_PARM 15 fps, ENOTTY ou EINVAL tolérés
    D->>E: encoder_for(GRBG, 324x240, stride, encoding)
    E-->>D: RawJpegEncoder
    D-->>F: start_streaming donne V4l2Source avec l'encodeur
```

## 6. Gestion des erreurs

| Couche | Type | Traitement |
|---|---|---|
| `domain` / `capture` | `CaptureError` | Classée par `recovery()` puis traitée par le superviseur |
| `server` | `ServerError` | Remonte à `main` (port occupé → sortie code 1) |
| Flux client | erreurs d'écriture socket | Fin silencieuse du flux (log `debug`), aucune propagation |
| `config` | `ConfigError` | Message clair et sortie code 2 (`--help`/`--version` gérés par clap) |
| Thread de capture | `CaptureThreadError` | `Fatal` (déjà signalée par `Failed`) ou `Panicked` (fin anormale, code 1) |
| `main` / `app` | `anyhow::Error` | Contexte ajouté (`.context(...)`), log `error`, code de sortie non nul |

Politique de reprise de la capture :

| `CaptureError` | `Recovery` | Comportement |
|---|---|---|
| `CorruptedFrame` (pas de `SOI`/`EOI`, tampon vide, drapeau `V4L2_BUF_FLAG_ERROR`, trame brute plus courte que la taille attendue) | `Skip` | Trame jetée, log `debug` ; au-delà de `max_corrupted_frames` trames invalides **consécutives** (défaut 30), le superviseur produit `CorruptedStream` |
| `CorruptedStream` | `Reopen` | Source rouverte comme après une déconnexion (§ 7.2) |
| `DriverFault` (panique de `v4l` interceptée) | `Reopen` | Source abandonnée puis recréée avec attente exponentielle (§ 7.2) |
| `Timeout` | `Reopen` | Webcam figée : la source est détruite puis recréée (choix lié au comportement de `v4l` 0.14, § 3.5) |
| `Disconnected`, `DeviceNotFound`, `Io` (dont `EINVAL`, `EBUSY`, et aucun format énuméré) | `Reopen` | Statut `Reconnecting`, attente exponentielle (1 s, 2 s, 4 s… max 30 s), nouvel appel à la fabrique — **uniquement tant qu'il y a des abonnés** ; sinon `Idle` |
| `PermissionDenied`, `NotACaptureDevice`, `UnsupportedFormat` (`CAMSTREAM_FORMAT` impossible, message listant l'offre de la caméra), `UnsupportedResolution` (taille inconvertible), `SourceNotAvailable` | `Fatal` | Statut `Failed`, fin du thread de capture avec l'erreur ; `main` l'observe (statut `watch` ou fin du thread) et annule le jeton racine, sortie code 1 (la politique `restart` de Docker prend le relais) |

Le superviseur reçoit un jeton **enfant** (§ 5.2) : annuler un `child_token()` n'annule pas
son parent. Le superviseur ne peut donc pas déclencher lui-même l'arrêt global ; c'est `main`
qui réagit à `Failed`.

Aucun `unwrap()`/`expect()` hors tests ; les invariants (ex. constantes non nulles) passent
par des constructeurs `const` ou sont commentés.

## 7. Cycle de vie de la capture, capture à la demande et reconnexion

```mermaid
stateDiagram-v2
    [*] --> Starting
    Starting --> Idle : sonde réussie ou webcam absente, aucun abonné
    Starting --> Streaming : source créée et abonnés présents
    Starting --> Reconnecting : erreur Reopen avec abonnés
    Starting --> Failed : erreur Fatal

    Idle --> Starting : premier abonné

    state Streaming {
        [*] --> Active
        Active --> Grace : demande à 0
        Grace --> Active : nouvel abonné avant l'échéance
    }
    Streaming --> Idle : échéance de grâce atteinte, source détruite
    Streaming --> Reconnecting : erreur Reopen, dont Timeout
    Streaming --> Failed : erreur Fatal

    Reconnecting --> Streaming : create() réussi après attente, première trame
    Reconnecting --> Reconnecting : nouvel échec, attente doublée
    Reconnecting --> Idle : plus aucun abonné
    Reconnecting --> Failed : erreur Fatal

    Idle --> Stopped : jeton annulé
    Starting --> Stopped : jeton annulé
    Streaming --> Stopped : jeton annulé
    Reconnecting --> Stopped : jeton annulé pendant l'attente
    Failed --> [*]
    Stopped --> [*]
    note right of Failed
        Atteint aussi depuis tout état
        si le thread de capture panique
    end note
```

`Active` et `Grace` sont des sous-états internes du superviseur ; l'état publié reste
`Streaming` dans les deux cas (la webcam est ouverte). `Starting` couvre la sonde initiale et
chaque ouverture déclenchée par un premier abonné ; `Streaming` n'est publié qu'à la
**première trame** (une source ouverte qui ne produit rien reste `Starting` ou `Reconnecting`).

### 7.1 Décisions prises à l'implémentation (points ouverts de la revue)

1. **Ordre sonde de démarrage / premier client.** Un client peut s'abonner pendant la sonde
   (le serveur écoute avant le lancement du thread de capture). Décision : si des abonnés sont
   présents à l'issue d'une sonde réussie, la source est **conservée** et sert directement
   (pas de fermeture/réouverture qui ajouterait la latence d'ouverture au premier spectateur).
   Si la sonde échoue avec une erreur `Reopen` alors que des abonnés attendent, la reconnexion
   démarre aussitôt (`Reconnecting`, tentative 1) ; sans abonné, l'état passe à `Idle`. Testé
   par `subscribers_present_at_startup_keep_the_probed_source` et
   `missing_camera_at_startup_is_retried_only_with_viewers` (`tests/supervisor.rs`).
2. **Fin du thread de capture sans `Failed` = fin anormale.** Une panique dans le thread de
   capture (bogue, ou `Drop` de `v4l` paniquant hors de `Released<T>`) arrête l'application avec
   le code 1, comme une erreur fatale : un thread de capture mort laisserait sinon un serveur
   « sain » qui ne diffuse plus rien. Mise en œuvre en deux niveaux :
   - un gardien RAII (`PanicGuard`, `stream/supervisor.rs`) publie
     `Failed { reason: "capture thread panicked" }` pendant le déroulement de la panique :
     `/health` passe à `503` et `app` réagit comme pour une erreur fatale ;
   - par défense en profondeur, `app` traite aussi la **fermeture du canal d'état sans
     `Failed`** comme une fin anormale, et `CaptureHandle::join` traduit la panique en
     `CaptureThreadError::Panicked(message)` (code 1 même si l'arrêt avait été demandé).
   Les paniques des `Drop` de `v4l` sont d'abord contenues dans l'adaptateur (`Released<T>`,
   § 3.5) : la ressource est perdue de toute façon et la source sera recréée. Limite : une
   double panique pendant un déroulement provoque un `abort` du processus (Docker redémarre le
   conteneur). Le profil `release` garde `panic = "unwind"` (défaut), indispensable à ces
   mécanismes.

### 7.2 Robustesse après la revue de la v1

1. **Paniques de `v4l` hors `Drop`.** `v4l` 0.14 panique aussi en dehors de ses `Drop` :
   `Capabilities::from` (`from_utf8(..).unwrap()` sur un nom de carte tronqué au milieu d'un
   caractère UTF-8), `Format::from` (`expect` sur un espace colorimétrique ou un champ inconnu
   d'un noyau plus récent que les bindings), `v4l2::open` (`CString::new(..).unwrap()`), la
   destruction de l'`Arena` quand `MmapStream::with_buffers` échoue en cours d'allocation, ou
   l'indexation des métadonnées par un index de tampon inattendu. Chaque appel à `v4l` de
   l'adaptateur passe donc par `capture::v4l2::guard::guarded`, qui intercepte la panique
   (`catch_unwind`) et la convertit en `CaptureError::DriverFault { operation, message }`.
   Contourner `query_caps` n'est pas possible sans `ioctl` direct, donc sans `unsafe`, interdit.
   **Choix `Reopen` plutôt que `Fatal`**, bien qu'un nom de carte invalide soit permanent :
   - la reprise n'a lieu qu'**en présence de spectateurs**, avec attente exponentielle
     plafonnée à 30 s : le coût d'une cause permanente est négligeable ;
   - l'erreur reste visible (`/health` : `reconnecting` avec le message ; log `error`) ;
   - `Fatal` donnerait code 1 puis une boucle de redémarrage Docker qui ne répare rien et
     rend le service indisponible, alors qu'une autre webcam branchée sur le même nœud, ou
     une panique transitoire (`munmap` en `EIO` pendant un débranchement), se rétablit seule.

   Limites : l'état laissé par la panique n'est jamais réutilisé (la source est abandonnée),
   mais une `Arena` dont la destruction a paniqué peut laisser des tampons mmap non libérés
   (fuite bornée au nombre de pannes) ; une double panique reste un `abort`.
2. **Trames corrompues en continu.** `CorruptedFrame` reste `Skip` pour une trame isolée,
   mais le superviseur compte les trames invalides **consécutives** ; au seuil
   `max_corrupted_frames` (`CAMSTREAM_MAX_CORRUPTED_FRAMES`, défaut **30**, soit ≈ 2 s à
   15 i/s, du même ordre que le délai de lecture), il produit
   `CaptureError::CorruptedStream { consecutive }` (`Reopen`) : la webcam est rouverte au lieu
   de produire indéfiniment des images inutilisables. Le compteur repart de zéro à chaque
   trame valide. Configurable, car le taux d'erreurs dépend de la webcam et du bus USB.
3. **Arrêt et délai de lecture.** Voir § 5.4 : `read_timeout < shutdown_timeout` validé au
   démarrage, et un join expiré ne transforme plus un arrêt demandé en code 1.
4. **`panic = "unwind"` exigé à la compilation.** `Released<T>`, `guarded` et `PanicGuard`
   reposent sur le déroulement des paniques ; `src/lib.rs` contient un `compile_error!` sous
   `#[cfg(panic = "abort")]` pour qu'un profil `panic = "abort"` ne les rende pas inopérants
   en silence.

Règles :

- l'attente de reconnexion est **interruptible** par le jeton (pas de `thread::sleep` de 30 s
  qui retarderait l'arrêt). `CancellationToken` n'offre **aucune attente synchrone** : la
  solution retenue est `tokio::runtime::Handle::block_on` sur un `select!` entre
  `cancelled()`, la demande et `tokio::time::sleep` (le `Handle` est injecté au superviseur,
  [ADR 0006](adr/0006-capture-a-la-demande.md)) ;
- toutes les attentes du thread de capture (premier abonné, attente exponentielle) sont des
  `Handle::block_on` sur un `select!` (jeton, demande, minuterie) : aucune attente active ;
- pendant `Reconnecting`, les clients restent connectés : ils ne reçoivent plus de trames,
  puis le flux reprend sur la **même connexion** quand la webcam revient ;
- l'attente exponentielle est interrompue si la demande tombe à 0 (→ `Idle`, tentatives
  remises à zéro) ; depuis `Idle`, la première tentative au retour d'un abonné est immédiate ;
- sans abonné, la webcam n'est pas surveillée : un débranchement n'est détecté qu'au client
  suivant ;
- l'ancienne source est détruite (RAII) **avant** la tentative suivante, pour libérer le
  périphérique ;
- le compteur de tentatives est remis à zéro dès qu'une trame est publiée.

Limite côté Docker : la reconnexion suppose que le nœud du périphérique reste valide dans le
conteneur après rebranchement (voir [deploiement.md](deploiement.md#7-reconnexion-de-la-webcam-dans-docker)).

## 8. Concurrence

| Activité | Exécution | Communication |
|---|---|---|
| Lecture V4L2, reconnexion, capture à la demande | Thread OS `camstream-capture` | `FrameHub::publish` (synchrone), `watch::Sender::send_replace`, `DemandReceiver` ; attentes via `Handle::block_on` |
| Serveur HTTP et flux clients | Runtime tokio multi-thread (une tâche par connexion) | `FrameSubscriber::next_frame().await` |
| Signaux | Tâche tokio (`tokio::signal::unix`) | `CancellationToken::cancel()` |

- Aucun verrou partagé entre capture et clients : uniquement des canaux (`broadcast`, `watch`).
- Limite de clients : `Arc<Semaphore>` et `try_acquire_owned()` (ADR 0004, décision 6) ;
  réservation atomique par construction, libération par `Drop` du permis.
- Demande (capture à la demande) : `watch<usize>` du `FrameHub`, incrémenté dans `subscribe`,
  décrémenté dans `Drop for FrameSubscriber`, observé par le superviseur.
- Threads du runtime : `worker_threads` laissé au défaut (nombre de cœurs du Pi) ; à réduire à 2
  si les mesures montrent une contention avec la capture.

### Formats bruts et conversion JPEG

Si la webcam ne propose pas MJPEG, le navigateur ne peut afficher ni du YUYV ni du Bayer : la
trame est encodée en JPEG sur le Pi ([ADR 0008](adr/0008-formats-bruts-et-conversion-jpeg.md)).
L'encodage est confiné aux adaptateurs de source (stratégie `FrameEncoder`, crate
`jpeg-encoder`, qualité `CAMSTREAM_JPEG_QUALITY`) afin que le contrat « trames JPEG » du port
reste vrai, et s'exécute **dans le thread `camstream-capture`**, dans l'appel bloquant
`next_frame` : le runtime tokio n'est jamais sollicité. Coût mesuré : 1,5 ms par trame
`GRBG` 324x240 en natif x86_64 (estimation Pi 4 : 3 à 5 ms) ; la conversion se poursuit
pendant le délai de grâce de la capture à la demande. En format brut, préférer des
résolutions ≤ 640x480 et des cadences de 10 à 15 i/s.

## 9. Observabilité

- `tracing` avec `EnvFilter` (`RUST_LOG`, défaut `info`).
- Champs structurés par client (`client_id`, `remote`) : `info` à la connexion et à la
  déconnexion (durée, trames envoyées, trames sautées) ; `warn` au refus `503`.
- `warn` à chaque perte de webcam et tentative de reconnexion, `info` au rétablissement.
- `info` à l'allumage et à l'extinction de la webcam (capture à la demande), avec la durée
  d'ouverture (`elapsed_ms`) et le délai jusqu'à la première trame (`first_frame_ms`).
- Couleurs ANSI seulement si la sortie est un terminal (`docker logs` reste lisible).
- Aucune trace par trame au-dessus du niveau `trace`.

### Éclairage (ADR 0009)

`LightService` reçoit les commandes par un canal `mpsc` borné et les exécute une par une sur le
thread `camstream-light` ; l'état ressort par un canal `watch`. Sans éclairage activé, ni thread
ni route n'existent.

```mermaid
sequenceDiagram
    participant N as Navigateur
    participant H as server::light
    participant S as Thread camstream-light
    participant L as Light (SPI)
    S->>L: set(false) au démarrage
    N->>H: PUT /light {"on":true}
    H->>S: Command::Set
    S->>L: set(true)
    alt succès
        S-->>H: LightState on
        H-->>N: 200 {"on":true}
    else port SPI en erreur
        S-->>H: LightState avec fault
        H-->>N: 503, dernier état et erreur
    end
    Note over S,L: SIGTERM : Command::Stop, puis set(false)
```

## 10. Évolutions prévues (non implémentées)

| Évolution | Impact |
|---|---|
| WebSocket / WebRTC | Nouvel adaptateur de transport abonné au `FrameHub` ; ADR dédié |
| Plusieurs caméras | Un couple `CaptureSupervisor` + `FrameHub` par caméra, routes `/cameras/{id}/stream.mjpg` |
| `/snapshot.jpg` | Nécessite de conserver la dernière trame (un `watch<Option<Frame>>` en plus du hub) |
| Authentification / TLS | Hors v1 ([ADR 0007](adr/0007-securite-reseau-local-v1.md)) : reverse proxy en amont ou VPN, nouvel ADR |
| Accélération de la conversion | NEON ou `turbojpeg` si les mesures sur le Pi l'exigent ([ADR 0008](adr/0008-formats-bruts-et-conversion-jpeg.md)) ; sauter la conversion pendant le délai de grâce sans abonné |
| Dernier format négocié dans `/health` en `idle` | Aujourd'hui exposé seulement en `streaming` (et dans les logs) |
| Correction d'image des capteurs bruts | Niveau de noir, gamma, Bayer 10/12 bits : non pris en charge |

## 11. Écarts entre la conception initiale et l'implémentation

| Élément | Conception initiale | Implémentation | Raison |
|---|---|---|---|
| `CaptureError` | 7 variantes, `Io` avec `#[from]` | + `NotACaptureDevice` et `SourceNotAvailable` (fatales) ; `#[from]` retiré | Nœud de métadonnées `/dev/video1` (erreur de configuration fréquente, sinon reconnexion sans fin) ; binaire compilé sans `v4l2` ; traduction explicite des `errno` |
| `CaptureHandle::join` | `Result<(), CaptureError>` | `Result<(), CaptureThreadError>` (`Fatal` / `Panicked`) | La panique est un concept de thread, pas une erreur de capture du domaine |
| Panique du thread de capture | Point ouvert | `PanicGuard` publie `Failed` ; canal fermé sans `Failed` = fin anormale (§ 7.1) | Décision de la revue |
| Sonde et abonnés présents | Point ouvert | Source conservée (§ 7.1) | Décision de la revue |
| `Streaming` | Publié à l'ouverture de la source | Publié à la première trame | `/health` ne dit `streaming` que si des images circulent |
| Demande du hub | `Arc<watch::Sender<usize>>` | `watch::Sender<usize>` cloné | `watch::Sender` est `Clone` (tokio ≥ 1.37) |
| `Server` | `run()` | `bind()` → `BoundServer { local_addr(), serve() }` + `run()` | Connaître le port réel (port 0 en test) ; erreur `Bind` avant le lancement de la capture |
| `AppConfig::load` | Renvoie `AppConfig` | `Command::load` renvoie `Serve(AppConfig)` ou `Healthcheck(HealthcheckConfig)` | Sous-commande `healthcheck` |
| `app` | « `App::from_config` » | `App::new` / `App::with_factory`, `BoundApp::run(shutdown)`, `Outcome` | Fabrique et signal injectés : cycle de vie testable |
| `MaxClients` | `server/mod.rs` | `server/mjpeg.rs`, réexporté | Proche de `ClientLimiter` qui l'utilise |
| `TcpOptions` | 4 champs | + `nodelay` | `TCP_NODELAY` recommandé au § 3.6 |
| `CameraReport` | `state`, `source`, `error` | + `attempt` (en `reconnecting`) | Diagnostic de la reconnexion |
| Validation de la vidéo | Non précisée | `capture::jpeg::complete_jpeg_len` (`SOI`/`EOI`, bourrage) | Spike 0001 : bourrage et trames tronquées possibles |
| `CAMSTREAM_JPEG_QUALITY` | Listée (repli YUYV, phase 2) | Implémentée (défaut 80), avec `CAMSTREAM_WHITE_BALANCE` | Caméra de l'utilisateur sans MJPEG (ADR 0008) |
| Repli YUYV | Phase 2, feature `yuyv`, `encoder.rs` dans `V4l2Source` | `capture/convert/` toujours compilé : YUYV **et** Bayer 8 bits, port `FrameEncoder` partagé avec la mire brute | ADR 0008 |
| Négociation du format | `S_FMT` MJPEG avec la demande, ajustée par le pilote | Énumération des formats, tailles et cadences, choix documenté (`capture::negotiation`), `S_PARM` en `ENOTTY` ou `EINVAL` toléré | ADR 0008 |
| `UnsupportedFormat` | `{ preference }` | `{ preference, offered }` + `UnsupportedResolution` | Message de diagnostic listant l'offre de la caméra |
| `SourceDescription` / `/health` | `pixel_format` MJPEG ou YUYV | + `encoding` (`native`/`software`), `jpeg_quality` ; formats Bayer | ADR 0008 |
| Runtime `current_thread` | Mise en garde | Refusé par `App::bind` (erreur explicite) | `Handle::block_on` n'y ferait pas avancer les minuteries |
| Paniques de `v4l` hors `Drop` | Non traitées | `guarded()` → `CaptureError::DriverFault` (`Reopen`) | Revue v1 (§ 7.2) |
| Trames corrompues en continu | `Skip` sans limite | `CorruptedStream` (`Reopen`) après `max_corrupted_frames` consécutives (défaut 30, configurable) | Revue v1 (§ 7.2) |
| `read_timeout` / `shutdown_timeout` | Indépendants | `read_timeout < shutdown_timeout` validé (code 2) ; join expiré = `warn`, issue inchangée | Faux code 1 à l'arrêt (revue v1) |
| En-têtes HTTP | Non prévus | `nosniff`, CSP stricte, `X-Frame-Options`, `Referrer-Policy` sur toutes les réponses ; script et style de la page servis à part | Revue v1 (ADR 0007) |
| Délai de `camstream healthcheck` | Par étape | Total (2 s par défaut < 3 s du `HEALTHCHECK`) | Le pire cas dépassait le délai de Docker (revue v1) |
| `panic = "abort"` | Non traité | `compile_error!` | Revue v1 (§ 7.2) |
