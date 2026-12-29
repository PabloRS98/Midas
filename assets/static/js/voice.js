/* Midas — voice.js (Web Speech API + MediaRecorder fallback) */
(function () {
  "use strict";

  var mediaRecorder = null;
  var audioChunks = [];
  var isRecording = false;
  var activeRecognition = null;

  function setStatus(btn, statusEl, text, recording) {
    if (statusEl) statusEl.textContent = text;
    if (btn) {
      btn.classList.toggle("is-recording", !!recording);
      btn.setAttribute("aria-pressed", recording ? "true" : "false");
    }
  }

  function postTranscript(text, statusEl, btn) {
    var form = new FormData();
    form.append("texto", text);
    var fetcher = window.MidasApp ? window.MidasApp.apiFetch : fetch;
    setStatus(btn, statusEl, "Procesando: \"" + text + "\"...", false);
    fetcher("/transacciones/voz", { method: "POST", body: form })
      .then(function (r) {
        if (r.ok) {
          if (window.MidasApp) window.MidasApp.showToast("Movimiento registrado por voz", { type: "success" });
          setTimeout(function () { window.location.reload(); }, 500);
        } else {
          setStatus(btn, statusEl, "No se pudo interpretar el comando de voz.", false);
        }
      })
      .catch(function () {
        setStatus(btn, statusEl, "Error de conexión al enviar voz.", false);
      });
  }

  function postAudioBlob(blob, statusEl, btn) {
    var form = new FormData();
    form.append("audio", blob, "nota.webm");
    var fetcher = window.MidasApp ? window.MidasApp.apiFetch : fetch;
    setStatus(btn, statusEl, "Transcribiendo audio...", false);
    fetcher("/transacciones/voz-audio", { method: "POST", body: form })
      .then(function (r) {
        if (r.ok) {
          if (window.MidasApp) window.MidasApp.showToast("Audio procesado", { type: "success" });
          setTimeout(function () { window.location.reload(); }, 600);
        } else {
          setStatus(btn, statusEl, "Error al transcribir el audio.", false);
        }
      })
      .catch(function () {
        setStatus(btn, statusEl, "Error de red al subir audio.", false);
      });
  }

  function startMediaRecorder(btn, statusEl) {
    if (!navigator.mediaDevices || !navigator.mediaDevices.getUserMedia) {
      setStatus(btn, statusEl, "Micrófono no disponible en este navegador.", false);
      return;
    }
    navigator.mediaDevices.getUserMedia({ audio: true })
      .then(function (stream) {
        audioChunks = [];
        mediaRecorder = new MediaRecorder(stream);
        mediaRecorder.addEventListener("dataavailable", function (ev) {
          if (ev.data && ev.data.size > 0) audioChunks.push(ev.data);
        });
        mediaRecorder.addEventListener("stop", function () {
          stream.getTracks().forEach(function (t) { t.stop(); });
          var blob = new Blob(audioChunks, { type: "audio/webm" });
          if (blob.size > 0) postAudioBlob(blob, statusEl, btn);
        });
        mediaRecorder.start();
        isRecording = true;
        setStatus(btn, statusEl, "Grabando audio… pulsa de nuevo para enviar.", true);
      })
      .catch(function () {
        setStatus(btn, statusEl, "Permiso de micrófono denegado.", false);
      });
  }

  function handleVoiceTrigger(btn) {
    var statusId = btn.getAttribute("data-voice-status");
    var statusEl = statusId ? document.getElementById(statusId) : null;

    if (isRecording) {
      isRecording = false;
      if (activeRecognition) {
        try { activeRecognition.stop(); } catch (e) {}
        activeRecognition = null;
      }
      if (mediaRecorder && mediaRecorder.state !== "inactive") {
        mediaRecorder.stop();
      }
      setStatus(btn, statusEl, "Finalizando…", false);
      return;
    }

    var SpeechRecognition = window.SpeechRecognition || window.webkitSpeechRecognition;
    if (SpeechRecognition) {
      var rec = new SpeechRecognition();
      rec.lang = document.documentElement.getAttribute("lang") === "en" ? "en-US" : "es-ES";
      rec.interimResults = false;
      rec.maxAlternatives = 1;
      activeRecognition = rec;
      isRecording = true;
      setStatus(btn, statusEl, "Escuchando… di ej. «Café 3,50 euros»", true);

      rec.addEventListener("result", function (ev) {
        var transcript = ev.results && ev.results[0] && ev.results[0][0]
          ? ev.results[0][0].transcript
          : "";
        isRecording = false;
        activeRecognition = null;
        if (transcript) {
          postTranscript(transcript, statusEl, btn);
        } else {
          setStatus(btn, statusEl, "No se detectó texto.", false);
        }
      });

      rec.addEventListener("error", function () {
        isRecording = false;
        activeRecognition = null;
        startMediaRecorder(btn, statusEl);
      });

      rec.addEventListener("end", function () {
        if (isRecording) {
          isRecording = false;
          activeRecognition = null;
          setStatus(btn, statusEl, "", false);
        }
      });

      try {
        rec.start();
      } catch (e) {
        isRecording = false;
        activeRecognition = null;
        startMediaRecorder(btn, statusEl);
      }
    } else {
      startMediaRecorder(btn, statusEl);
    }
  }

  function init() {
    document.addEventListener("click", function (ev) {
      var btn = ev.target.closest("[data-action='voice-input']");
      if (!btn) return;
      ev.preventDefault();
      handleVoiceTrigger(btn);
    });
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", init);
  } else {
    init();
  }
})();
