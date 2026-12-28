// Script de la page d'accueil de Camstream (servi par GET /camstream.js).
// Il masque le message d'attente dès la première image, relance le flux si la connexion
// tombe (redémarrage, Wi-Fi), et commande la lumière si l'éclairage est activé. Chargé avec « defer » :
// le DOM est prêt quand il s'exécute.
"use strict";

const img = document.getElementById("stream");
const message = document.getElementById("message");
let retry = null;
let watch = null;

function shown() {
  img.classList.remove("waiting");
  message.hidden = true;
  // Première image affichée : la surveillance périodique n'a plus d'utilité.
  clearInterval(watch);
}

img.addEventListener("load", shown);
// Selon le navigateur, « load » n'est pas toujours émis pour un flux multipart (ni
// avant l'ajout de cet écouteur) : on surveille aussi l'apparition de la première image,
// jusqu'à ce qu'elle soit affichée (puis de nouveau après chaque relance du flux).
function watchFirstImage() {
  clearInterval(watch);
  watch = setInterval(() => { if (img.naturalWidth > 0) shown(); }, 250);
}
watchFirstImage();

function failed() {
  img.classList.add("waiting");
  message.hidden = false;
  message.textContent = "Connexion au flux perdue, nouvelle tentative…";
  clearTimeout(retry);
  retry = setTimeout(() => {
    img.src = "/stream.mjpg?t=" + Date.now();
    watchFirstImage();
  }, 3000);
}

img.addEventListener("error", failed);
// Avec « defer », l'image commence à charger avant l'exécution du script : un échec
// immédiat (503 au-delà de la limite de clients, serveur absent) peut précéder l'ajout
// de l'écouteur. Une image « complete » sans dimensions est une image en échec.
if (img.complete && img.naturalWidth === 0) failed();

// --- Éclairage ---------------------------------------------------------------
const LIGHT_POLL_MS = 3000;
const LIGHT_TIMEOUT_MS = 5000;
const light = document.getElementById("light");
const lightButton = document.getElementById("light-button");
const lightMessage = document.getElementById("light-message");
let lightOn = false;
// Numéro de la dernière commande : une lecture partie avant elle est périmée.
let lightCommands = 0;

function showLight(state) {
  lightOn = state.on;
  light.hidden = false;
  lightButton.setAttribute("aria-pressed", String(lightOn));
  // Le libellé ne change pas l'état annoncé par aria-pressed ; le message, lui, est
  // annoncé par les lecteurs d'écran, donc réécrit seulement s'il change.
  setLightMessage(state.error
    ? "La lumière ne répond pas. Vérifiez la configuration du port SPI."
    : "");
}

function setLightMessage(text) {
  if (lightMessage.textContent !== text) lightMessage.textContent = text;
}

// Renvoie l'état, ou null si l'éclairage est désactivé (404).
async function requestLight(options) {
  const response = await fetch("/light", {
    ...options, signal: AbortSignal.timeout(LIGHT_TIMEOUT_MS),
  });
  if (response.status === 404) return null;
  // 503 : commande en échec, mais le corps porte l'état et l'erreur.
  if (!response.ok && response.status !== 503) throw new Error("HTTP " + response.status);
  return response.json();
}

async function pollLight() {
  const command = lightCommands;
  let enabled = true;
  try {
    const state = document.hidden && !light.hidden ? undefined : await requestLight();
    if (state === null) {
      enabled = false;
      light.hidden = true;
    } else if (state && command === lightCommands) {
      showLight(state);
    }
  } catch {
    // Serveur injoignable : le flux vidéo affiche déjà le message, on réessaie.
  }
  if (enabled) setTimeout(pollLight, LIGHT_POLL_MS);
}

lightButton.addEventListener("click", async () => {
  lightCommands += 1;
  lightButton.disabled = true;
  try {
    const state = await requestLight({
      method: "PUT",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ on: !lightOn }),
    });
    if (state) showLight(state);
  } catch {
    setLightMessage("Camstream n'a pas répondu : vérifiez l'état de la lumière.");
  } finally {
    // Périme aussi une lecture partie pendant la commande.
    lightCommands += 1;
    lightButton.disabled = false;
    lightButton.focus();
  }
});

pollLight();
