/* Midas — animations.js (Pack Ultra-Fintech, strict CSP clean) */
(function () {
  "use strict";

  var REDUCED_KEY = "midas_reduced_motion";
  var LINE_HEIGHT_EM = 1.15;
  var modalObserver = null;

  function isReducedMotion() {
    if (document.documentElement.classList.contains("reduced-motion")) {
      return true;
    }
    return Boolean(
      window.matchMedia &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches
    );
  }

  function isPrivacyMode() {
    return document.documentElement.classList.contains("privacy");
  }

  function isVisible(el) {
    if (!el || el.hidden) return false;
    var style = window.getComputedStyle(el);
    return style.display !== "none" && style.visibility !== "hidden";
  }

  /* ── Staggered Entrances (Anime.js, subtle & fast) ── */
  function initEntrances() {
    if (isReducedMotion() || typeof window.anime !== "function") return;
    var selector =
      ".hero-main, .hero-stat-card, .open-chart-grid > .card, " +
      ".group-section, .asset-card, .xray-card, .kpi-card";
    var nodes = Array.prototype.slice.call(document.querySelectorAll(selector));
    var els = nodes.filter(function (el) {
      return el.dataset.animDone !== "1" && isVisible(el);
    });
    if (!els.length) return;

    els.forEach(function (el) {
      el.dataset.animDone = "1";
    });

    window.anime({
      targets: els,
      translateY: [6, 0],
      delay: window.anime.stagger(20),
      duration: 200,
      easing: "easeOutCubic"
    });
  }

  /* ── Apple-Wallet Rolling Digits (NumberFlow-style reel) ── */
  function restoreRollingDigits(el) {
    if (!el.dataset.rawText) return;
    el.textContent = el.dataset.rawText;
    delete el.dataset.nfDone;
  }

  function initRollingDigits() {
    var targets = document.querySelectorAll(".hero-number, .hero-stat-value, .kpi-value");
    if (!targets.length) return;

    var reduced = isReducedMotion();
    var privacy = isPrivacyMode();
    var canAnimate = !reduced && !privacy && typeof window.anime === "function";
    var reelsToAnimate = [];

    targets.forEach(function (el) {
      if (typeof el.dataset.rawText === "undefined") {
        el.dataset.rawText = (el.textContent || "").trim();
      }
      var raw = el.dataset.rawText;
      if (!raw) return;
      el.setAttribute("aria-label", raw);

      if (reduced || privacy) {
        if (el.dataset.nfDone === "1") {
          restoreRollingDigits(el);
        }
        return;
      }

      if (el.dataset.nfDone === "1") return;
      if (!/[0-9]/.test(raw)) return;

      el.dataset.nfDone = "1";
      var frag = document.createDocumentFragment();

      for (var i = 0; i < raw.length; i++) {
        var ch = raw.charAt(i);
        if (/[0-9]/.test(ch)) {
          var slot = document.createElement("span");
          slot.className = "nf-slot";
          slot.setAttribute("aria-hidden", "true");

          var reel = document.createElement("span");
          reel.className = "nf-reel";
          reel.setAttribute("data-digit", ch);

          for (var d = 0; d <= 9; d++) {
            var digitSpan = document.createElement("span");
            digitSpan.className = "nf-d";
            digitSpan.textContent = String(d);
            reel.appendChild(digitSpan);
          }

          slot.appendChild(reel);
          frag.appendChild(slot);
          reelsToAnimate.push(reel);
        } else {
          var charSpan = document.createElement("span");
          charSpan.className = "nf-char";
          charSpan.setAttribute("aria-hidden", "true");
          charSpan.textContent = ch === " " ? "\u00A0" : ch;
          frag.appendChild(charSpan);
        }
      }

      el.textContent = "";
      el.appendChild(frag);
    });

    if (!canAnimate || !reelsToAnimate.length) return;

    reelsToAnimate.forEach(function (reel, idx) {
      var targetDigit = parseInt(reel.getAttribute("data-digit"), 10);
      if (isNaN(targetDigit)) targetDigit = 0;
      window.anime({
        targets: reel,
        translateY: ["0em", (-targetDigit * LINE_HEIGHT_EM) + "em"],
        duration: 320,
        delay: idx * 18,
        easing: "easeOutQuart"
      });
    });
  }

  /* ── AutoAnimate FLIP ── */
  function initAutoAnimate() {
    if (isReducedMotion() || typeof window.autoAnimate !== "function") return;
    var selector =
      "#assets-view-cards, .holding-list, #assets-view-table tbody, .asset-grid, .asset-group-list, .cards-grid, [data-auto-animate], tbody[data-filterable]";
    var containers = document.querySelectorAll(selector);
    containers.forEach(function (el) {
      if (el.dataset.aaBound === "1") return;
      el.dataset.aaBound = "1";
      try {
        window.autoAnimate(el, { duration: 220, easing: "ease-out" });
      } catch (e) {
        /* ignore unsupported containers */
      }
    });
  }

  /* ── Modal & Command Palette spring ── */
  function animateOverlayTarget(target) {
    if (isReducedMotion() || typeof window.anime !== "function" || !target) return;

    var animTarget = null;
    if (
      (target.classList.contains("modal-backdrop") ||
        target.classList.contains("cmd-backdrop")) &&
      target.classList.contains("is-open")
    ) {
      animTarget = target.querySelector(".modal, .cmd-dialog, .cmd-palette");
    } else if (
      target.tagName === "DIALOG" &&
      (target.id === "midas-modal" || target.id === "midas-palette") &&
      target.hasAttribute("open")
    ) {
      animTarget = target;
    }

    if (!animTarget) return;

    window.anime({
      targets: animTarget,
      scale: [0.96, 1],
      opacity: [0, 1],
      duration: 200,
      easing: "easeOutCubic"
    });
  }

  function initModalObserver() {
    if (modalObserver || typeof MutationObserver !== "function" || !document.body) return;
    modalObserver = new MutationObserver(function (mutations) {
      mutations.forEach(function (m) {
        if (m.type !== "attributes") return;
        animateOverlayTarget(m.target);
      });
    });
    modalObserver.observe(document.body, {
      attributes: true,
      attributeFilter: ["class", "open"],
      subtree: true
    });
  }

  /* ── Reduced-motion toggle wiring ── */
  function syncReducedMotionToggle() {
    var toggle = document.getElementById("toggle-reduced-motion");
    if (!toggle) return;
    try {
      toggle.checked = localStorage.getItem(REDUCED_KEY) === "1";
    } catch (e) {
      toggle.checked = document.documentElement.classList.contains("reduced-motion");
    }
  }

  function bindReducedMotionToggle() {
    document.addEventListener("change", function (ev) {
      var target = ev.target;
      if (!target || target.id !== "toggle-reduced-motion") return;
      var enabled = Boolean(target.checked);
      try {
        localStorage.setItem(REDUCED_KEY, enabled ? "1" : "0");
      } catch (e) {
        /* ignore storage errors */
      }
      document.documentElement.classList.toggle("reduced-motion", enabled);
      initRollingDigits();
      if (!enabled) {
        initAutoAnimate();
      }
      if (window.MidasCharts && typeof window.MidasCharts.renderAll === "function") {
        window.MidasCharts.renderAll(document);
      }
    });
  }

  function initAnimations() {
    syncReducedMotionToggle();
    initEntrances();
    initRollingDigits();
    initAutoAnimate();
    initModalObserver();
  }

  window.midasRefreshAnimations = initAnimations;

  bindReducedMotionToggle();

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", initAnimations);
  } else {
    initAnimations();
  }

  function onHtmxUpdate(ev) {
    var targetId = ev.detail && ev.detail.target && ev.detail.target.id;
    if (targetId === "evolution-card") {
      initEntrances();
      initAutoAnimate();
      return;
    }
    initAnimations();
  }

  document.addEventListener("htmx:afterSwap", onHtmxUpdate);
  document.addEventListener("htmx:afterSettle", onHtmxUpdate);
})();
