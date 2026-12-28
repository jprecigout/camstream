//! Éclairage de bout en bout : `/light`, isolation de la vidéo, extinction à l'arrêt.

mod support;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use camstream::app::{App, Outcome};
use camstream::config::AppConfig;
use camstream::domain::{DevicePath, Light, LightError, LightFactory};
use hyper::{Method, StatusCode};
use support::{body_text, eventually, get, request, send, test_config, MultipartReader, TestApp};

const JSON: (&str, &str) = ("content-type", "application/json");

/// Lumière de test (pattern **Strategy**) : journal des commandes et port débranchable.
#[derive(Clone, Default)]
struct FakeLight {
    log: Arc<Mutex<Vec<bool>>>,
    missing: Arc<AtomicBool>,
}

impl Light for FakeLight {
    fn set(&mut self, on: bool) -> Result<(), LightError> {
        self.log.lock().unwrap().push(on);
        Ok(())
    }
}

impl LightFactory for FakeLight {
    fn create(&self) -> Result<Box<dyn Light>, LightError> {
        if self.missing.load(Ordering::SeqCst) {
            return Err(LightError::DeviceNotFound(DevicePath::new(
                "/dev/spidev0.0",
            )));
        }
        Ok(Box::new(self.clone()))
    }
}

async fn start(light: &FakeLight) -> TestApp {
    let app = App::new(test_config()).with_light_factory(Box::new(light.clone()));
    TestApp::start_app(app).await
}

async fn put(app: &TestApp, body: &str) -> (StatusCode, String) {
    let response = send(app.addr, Method::PUT, "/light", &[JSON], body).await;
    (response.status(), body_text(response).await)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disabled_light_does_not_exist() {
    let app = TestApp::start(test_config(), None).await;
    for method in [Method::GET, Method::PUT] {
        let response = request(app.addr, method, "/light").await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
    assert_eq!(app.stop().await, Outcome::Stopped);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn state_is_shared_and_leds_are_off_after_the_shutdown() {
    let light = FakeLight::default();
    let app = start(&light).await;
    let on = (StatusCode::OK, r#"{"on":true}"#.to_owned());
    assert_eq!(put(&app, r#"{"on":true}"#).await, on);
    // Autre connexion, donc autre navigateur : même état.
    assert_eq!(body_text(get(app.addr, "/light").await).await, on.1);
    assert_eq!(app.stop().await, Outcome::Stopped);
    assert_eq!(*light.log.lock().unwrap(), [false, true, false]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missing_port_leaves_the_video_running_and_is_retried() {
    let light = FakeLight::default();
    light.missing.store(true, Ordering::SeqCst);
    let app = start(&light).await;
    let (status, body) = put(&app, r#"{"on":true}"#).await;
    assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
    assert!(
        body.contains(r#""on":false"#) && body.contains("/dev/spidev0.0"),
        "{body}"
    );
    assert_eq!(
        get(app.addr, "/light").await.status(),
        StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(get(app.addr, "/health").await.status(), StatusCode::OK);
    let mut video = MultipartReader::new(get(app.addr, "/stream.mjpg").await);
    assert!(video.next_part().await.is_some());

    light.missing.store(false, Ordering::SeqCst);
    assert_eq!(put(&app, r#"{"on":true}"#).await.0, StatusCode::OK);
    assert_eq!(get(app.addr, "/light").await.status(), StatusCode::OK);
    drop(video);
    assert_eq!(app.stop().await, Outcome::Stopped);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn malformed_and_cross_site_commands_are_refused() {
    let light = FakeLight::default();
    let app = start(&light).await;
    eventually("initial off", || light.log.lock().unwrap().len() == 1).await;
    let huge = format!(r#"{{"on":true,"padding":"{}"}}"#, "x".repeat(300));
    for body in ["", "true", "{}", r#"{"on":"yes"}"#, &huge] {
        let (status, _) = put(&app, body).await;
        assert!(status.is_client_error(), "{body}: {status}");
    }
    // Formulaire d'un autre site : type de contenu refusé.
    let form = send(
        app.addr,
        Method::PUT,
        "/light",
        &[("content-type", "text/plain")],
        r#"{"on":true}"#,
    )
    .await;
    assert_eq!(form.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    assert_eq!(
        request(app.addr, Method::POST, "/light").await.status(),
        StatusCode::METHOD_NOT_ALLOWED
    );
    // Pré-vérification CORS : aucune autorisation, le navigateur n'envoie pas le `PUT`.
    let preflight = send(
        app.addr,
        Method::OPTIONS,
        "/light",
        &[
            ("origin", "http://evil.example"),
            ("access-control-request-method", "PUT"),
        ],
        "",
    )
    .await;
    assert!(!preflight.status().is_success());
    assert!(preflight
        .headers()
        .keys()
        .all(|name| !name.as_str().starts_with("access-control-")));
    assert_eq!(*light.log.lock().unwrap(), [false]);
    assert_eq!(app.stop().await, Outcome::Stopped);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn configured_simulated_light_works() {
    let camstream::config::Command::Serve(AppConfig { light, .. }) =
        camstream::config::Command::try_parse_from(["camstream", "--light", "simulated"]).unwrap()
    else {
        panic!("expected serve")
    };
    let app = TestApp::start(
        AppConfig {
            light,
            ..test_config()
        },
        None,
    )
    .await;
    assert_eq!(put(&app, r#"{"on":true}"#).await.0, StatusCode::OK);
    assert_eq!(app.stop().await, Outcome::Stopped);
}
