//! Service d'éclairage : exécute les commandes une par une sur un thread dédié et
//! publie l'état de la lumière.
//!
//! Passage de messages plutôt que verrou : les commandes arrivent par un canal `mpsc`
//! borné, l'état ressort par un canal `watch` (pattern **Observer**).

use std::io;
use std::thread::JoinHandle;

use tokio::sync::{mpsc, oneshot, watch};

use crate::domain::{Light, LightError, LightFactory};

/// Commandes en attente au plus ; au-delà, l'appelant patiente.
const COMMAND_CAPACITY: usize = 8;

/// Message rendu quand le thread d'éclairage n'existe pas ou plus.
const STOPPED: &str = "light service is not running";

/// État de la lumière.
///
/// Un WS2812B ne renvoie aucune information : `on` est la dernière commande envoyée
/// **avec succès**, pas une mesure.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LightState {
    /// Dernière commande réussie (éteinte au départ).
    pub on: bool,
    /// Erreur de la dernière commande, `None` si elle a réussi.
    pub fault: Option<String>,
}

/// Message adressé au thread d'éclairage.
#[derive(Debug)]
enum Command {
    /// Allumer ou éteindre, puis renvoyer l'état obtenu.
    Set {
        on: bool,
        reply: oneshot::Sender<LightState>,
    },
    /// Éteindre et terminer le thread.
    Stop,
}

/// Accès à la lumière pour les transports (clone peu coûteux).
#[derive(Debug, Clone)]
pub struct LightHandle {
    commands: mpsc::Sender<Command>,
    state: watch::Receiver<LightState>,
}

impl LightHandle {
    /// État courant.
    pub fn state(&self) -> LightState {
        let state = self.state.borrow().clone();
        // Émetteur disparu : le thread est arrêté, l'état ne sera plus tenu à jour.
        if self.state.has_changed().is_err() {
            return stopped(state);
        }
        state
    }

    /// Allume ou éteint, et renvoie l'état obtenu (`fault` renseigné en cas d'échec).
    pub async fn set(&self, on: bool) -> LightState {
        let (reply, answer) = oneshot::channel();
        if self
            .commands
            .send(Command::Set { on, reply })
            .await
            .is_err()
        {
            return stopped(self.state());
        }
        match answer.await {
            Ok(state) => state,
            Err(_) => stopped(self.state()),
        }
    }
}

/// Même état, marqué en erreur faute de thread d'éclairage.
fn stopped(state: LightState) -> LightState {
    LightState {
        on: state.on,
        fault: Some(STOPPED.to_owned()),
    }
}

/// Service non démarré.
pub struct LightService {
    factory: Box<dyn LightFactory>,
    light: Option<Box<dyn Light>>,
    receiver: mpsc::Receiver<Command>,
    state: watch::Sender<LightState>,
    handle: LightHandle,
}

impl LightService {
    /// Prépare le service ; aucun accès au matériel avant [`LightService::spawn`].
    pub fn new(factory: Box<dyn LightFactory>) -> Self {
        let (commands, receiver) = mpsc::channel(COMMAND_CAPACITY);
        let (state, observer) = watch::channel(LightState::default());
        Self {
            factory,
            light: None,
            receiver,
            state,
            handle: LightHandle {
                commands,
                state: observer,
            },
        }
    }

    /// Accès à la lumière pour les transports.
    pub fn handle(&self) -> LightHandle {
        self.handle.clone()
    }

    /// Démarre le thread, qui commence par éteindre la lumière.
    pub fn spawn(self) -> io::Result<LightThread> {
        let commands = self.handle.commands.clone();
        let thread = std::thread::Builder::new()
            .name("camstream-light".into())
            .spawn(move || self.run())?;
        Ok(LightThread { commands, thread })
    }

    /// Boucle du thread d'éclairage.
    fn run(mut self) {
        // Les LED gardent leur couleur tant qu'elles sont alimentées : un arrêt brutal
        // a pu les laisser allumées.
        self.apply(false);
        while let Some(command) = self.receiver.blocking_recv() {
            match command {
                Command::Set { on, reply } => {
                    self.apply(on);
                    // Client parti avant la réponse : la commande reste appliquée.
                    let _ = reply.send(self.state.borrow().clone());
                }
                Command::Stop => break,
            }
        }
        self.apply(false);
    }

    /// Exécute une commande et publie l'état obtenu.
    fn apply(&mut self, on: bool) {
        match self.try_set(on) {
            Ok(()) => {
                self.state.send_replace(LightState { on, fault: None });
            }
            Err(error) => {
                tracing::warn!(%error, on, "light command failed");
                // Le port est rouvert à la commande suivante.
                self.light = None;
                self.state
                    .send_modify(|state| state.fault = Some(error.to_string()));
            }
        }
    }

    /// Ouvre la lumière si nécessaire, puis envoie la commande.
    fn try_set(&mut self, on: bool) -> Result<(), LightError> {
        let light = match &mut self.light {
            Some(light) => light,
            empty => empty.insert(self.factory.create()?),
        };
        light.set(on)
    }
}

/// Thread d'éclairage démarré.
#[derive(Debug)]
pub struct LightThread {
    commands: mpsc::Sender<Command>,
    thread: JoinHandle<()>,
}

impl LightThread {
    /// Éteint la lumière et attend la fin du thread (à borner par l'appelant).
    /// Renvoie `false` si le thread s'est terminé par une panique.
    pub async fn stop(self) -> bool {
        // Échec d'envoi : thread déjà terminé, il ne reste qu'à le joindre.
        let _ = self.commands.send(Command::Stop).await;
        let join = tokio::task::spawn_blocking(move || self.thread.join().is_ok());
        join.await.unwrap_or(false)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    use super::*;

    /// Lumière de test : journal des commandes et échecs programmés.
    #[derive(Clone, Default)]
    struct Recorder {
        log: Arc<Mutex<Vec<bool>>>,
        failures: Arc<Mutex<VecDeque<bool>>>,
        opened: Arc<Mutex<usize>>,
    }

    impl Light for Recorder {
        fn set(&mut self, on: bool) -> Result<(), LightError> {
            if self.failures.lock().unwrap().pop_front() == Some(true) {
                return Err(LightError::Io(io::ErrorKind::BrokenPipe.into()));
            }
            self.log.lock().unwrap().push(on);
            Ok(())
        }
    }

    impl LightFactory for Recorder {
        fn create(&self) -> Result<Box<dyn Light>, LightError> {
            *self.opened.lock().unwrap() += 1;
            Ok(Box::new(self.clone()))
        }
    }

    fn start(recorder: &Recorder) -> (LightHandle, LightThread) {
        let service = LightService::new(Box::new(recorder.clone()));
        (service.handle(), service.spawn().unwrap())
    }

    #[tokio::test]
    async fn turns_off_at_start_and_stop() {
        let recorder = Recorder::default();
        let (handle, thread) = start(&recorder);
        assert_eq!(
            handle.set(true).await,
            LightState {
                on: true,
                fault: None
            }
        );
        assert!(handle.state().on);
        assert!(thread.stop().await);
        assert_eq!(*recorder.log.lock().unwrap(), [false, true, false]);
        assert_eq!(*recorder.opened.lock().unwrap(), 1);
        // Une commande tardive ne rallume pas les LED.
        assert_eq!(handle.set(true).await.fault.as_deref(), Some(STOPPED));
        assert_eq!(handle.state().fault.as_deref(), Some(STOPPED));
    }

    #[tokio::test]
    async fn failure_keeps_the_last_state_and_next_command_reopens() {
        let recorder = Recorder::default();
        recorder
            .failures
            .lock()
            .unwrap()
            .extend([false, false, true]);
        let (handle, thread) = start(&recorder);
        assert!(handle.set(true).await.fault.is_none());
        let failed = handle.set(false).await;
        assert!(failed.on && failed.fault.is_some(), "{failed:?}");
        assert_eq!(handle.set(false).await, LightState::default());
        assert_eq!(*recorder.opened.lock().unwrap(), 2);
        assert!(thread.stop().await);
    }

    #[tokio::test]
    async fn simultaneous_commands_are_serialized() {
        let recorder = Recorder::default();
        let (handle, thread) = start(&recorder);
        let commands: Vec<_> = (0..40)
            .map(|index| {
                let handle = handle.clone();
                tokio::spawn(async move { handle.set(index % 2 == 0).await })
            })
            .collect();
        for command in commands {
            assert!(command.await.unwrap().fault.is_none());
        }
        // La commande initiale, puis les 40 autres ; l'état suit la dernière exécutée.
        let log = recorder.log.lock().unwrap().clone();
        assert_eq!(log.len(), 41);
        assert_eq!(handle.state().on, *log.last().unwrap());
        assert!(thread.stop().await);
    }
}
