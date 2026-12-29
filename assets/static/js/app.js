/* Midas — app.js (strict CSP, zero inline scripts) */
(function () {
  "use strict";

  var THEME_COLORS = {
    "midnight-blue": "#080a0f",
    "midas-dark": "#140b05",
    "oled-black": "#000000",
    "nordic-slate": "#1e232b",
    "vintage-light": "#ece2ca",
    "olympus-light": "#f6f4ee",
    "clean-light": "#f6f7f9"
  };

  var MODULE_PRESETS = {
    personal: {
      inversiones: false,
      movimientos: true,
      presupuestos: true,
      recurrentes: true,
      metas: true,
      pasivos: true,
      compartidos: true,
      rebalanceo: false,
      fiscalidad: false,
      fire: false,
      voz_ia: true
    },
    investments: {
      inversiones: true,
      movimientos: false,
      presupuestos: false,
      recurrentes: false,
      metas: false,
      pasivos: false,
      compartidos: false,
      rebalanceo: true,
      fiscalidad: true,
      fire: true,
      voz_ia: true
    },
    full: {
      inversiones: true,
      movimientos: true,
      presupuestos: true,
      recurrentes: true,
      metas: true,
      pasivos: true,
      compartidos: true,
      rebalanceo: true,
      fiscalidad: true,
      fire: true,
      voz_ia: true
    }
  };

  function getCsrfToken() {
    var meta = document.querySelector('meta[name="csrf-token"]');
    return meta ? meta.getAttribute("content") || "" : "";
  }

  function apiFetch(url, options) {
    var opts = Object.assign({ credentials: "same-origin" }, options || {});
    opts.headers = Object.assign({}, opts.headers || {});
    var method = (opts.method || "GET").toUpperCase();
    if (method !== "GET" && method !== "HEAD") {
      var token = getCsrfToken();
      if (token && !opts.headers["X-CSRF-Token"]) {
        opts.headers["X-CSRF-Token"] = token;
      }
    }
    return fetch(url, opts);
  }

  /* ── Theme Management ── */
  function setTheme(theme, persistServer) {
    if (!THEME_COLORS[theme]) return;
    document.documentElement.setAttribute("data-theme", theme);
    try {
      localStorage.setItem("midas_theme", theme);
    } catch (e) {}

    var meta = document.querySelector('meta[name="theme-color"]');
    if (meta) meta.setAttribute("content", THEME_COLORS[theme]);

    document.querySelectorAll("[data-set-theme]").forEach(function (btn) {
      var active = btn.getAttribute("data-set-theme") === theme;
      btn.classList.toggle("is-active", active);
      btn.setAttribute("aria-pressed", active ? "true" : "false");
    });

    if (persistServer !== false) {
      var form = new FormData();
      form.append("theme", theme);
      apiFetch("/api/preferencias/tema", { method: "POST", body: form }).catch(function () {});
    }

    document.dispatchEvent(new CustomEvent("midas:theme-change", { detail: { theme: theme } }));
  }

  var VALID_TEXT_SIZES = {
    normal: true,
    large: true,
    "very-large": true
  };

  function syncTextSizeButtons() {
    var current = document.documentElement.getAttribute("data-text-size") || "normal";
    if (!VALID_TEXT_SIZES[current]) current = "normal";
    document.querySelectorAll("[data-set-text-size]").forEach(function (btn) {
      var active = btn.getAttribute("data-set-text-size") === current;
      btn.classList.toggle("is-active", active);
      btn.setAttribute("aria-pressed", active ? "true" : "false");
    });
  }

  function setTextSize(size, persist) {
    if (!VALID_TEXT_SIZES[size]) return;
    document.documentElement.setAttribute("data-text-size", size);
    if (persist !== false) {
      try {
        localStorage.setItem("midas_text_size", size);
      } catch (e) {}
    }
    syncTextSizeButtons();
  }

  /* ── Privacy Mode ── */
  function togglePrivacy(force) {
    var root = document.documentElement;
    var next = typeof force === "boolean" ? force : !root.classList.contains("privacy");
    root.classList.toggle("privacy", next);
    try {
      localStorage.setItem("midas_privacy", next ? "1" : "0");
    } catch (e) {}
    document.querySelectorAll("[data-action='toggle-privacy']").forEach(function (btn) {
      btn.setAttribute("aria-pressed", next ? "true" : "false");
      btn.classList.toggle("is-active", next);
    });
  }

  /* ── Sidebar Collapse ── */
  function toggleSidebar() {
    var root = document.documentElement;
    var next = !root.classList.contains("sidebar-collapsed");
    root.classList.toggle("sidebar-collapsed", next);
    try {
      localStorage.setItem("midas_sidebar_collapsed", next ? "1" : "0");
    } catch (e) {}
  }

  /* ── Popovers (Theme ▴ & Mobile More ▾) ── */
  function closePopovers(except) {
    document.querySelectorAll(".popover.is-open, .mobile-drawer.is-open").forEach(function (el) {
      if (el !== except) el.classList.remove("is-open");
    });
    document.querySelectorAll("[aria-expanded='true'][data-popover-target]").forEach(function (btn) {
      var target = document.getElementById(btn.getAttribute("data-popover-target"));
      if (target !== except) btn.setAttribute("aria-expanded", "false");
    });
  }

  function togglePopover(btn) {
    var targetId = btn.getAttribute("data-popover-target");
    var target = targetId ? document.getElementById(targetId) : null;
    if (!target) return;
    var opening = !target.classList.contains("is-open");
    closePopovers(target);
    target.classList.toggle("is-open", opening);
    btn.setAttribute("aria-expanded", opening ? "true" : "false");
  }

  /* ── Active Navigation Sync (for HTMX partial swaps & history) ── */
  function resolveNavKey(pathname) {
    var path = (pathname || "/").split("?")[0].split("#")[0];
    if (path.length > 1 && path.charAt(path.length - 1) === "/") {
      path = path.slice(0, -1);
    }
    if (path === "/") return "/";
    if (path === "/activos" || path.indexOf("/activos/") === 0) return "/activos";
    if (path === "/operaciones" || path.indexOf("/operaciones/") === 0) return "/operaciones";
    if (
      path === "/transacciones" || path.indexOf("/transacciones/") === 0 ||
      path === "/categorias" || path.indexOf("/categorias/") === 0 ||
      path === "/reglas" || path.indexOf("/reglas/") === 0
    ) return "/transacciones";
    if (path === "/presupuestos" || path.indexOf("/presupuestos/") === 0) return "/presupuestos";
    if (path === "/metas" || path.indexOf("/metas/") === 0) return "/metas";
    if (
      path === "/recurrentes" || path.indexOf("/recurrentes/") === 0 ||
      path === "/calendario" || path.indexOf("/calendario/") === 0
    ) return "/recurrentes";
    if (path === "/compartidos" || path.indexOf("/compartidos/") === 0) return "/compartidos";
    if (
      path === "/analisis" || path.indexOf("/analisis/") === 0 ||
      path === "/rebalanceo" || path.indexOf("/rebalanceo/") === 0 ||
      path === "/fiscalidad" || path.indexOf("/fiscalidad/") === 0 ||
      path === "/fire" || path.indexOf("/fire/") === 0
    ) return "/analisis";
    if (path === "/ajustes" || path.indexOf("/ajustes/") === 0) return "/ajustes";
    return path;
  }

  function syncActiveNav(pathname) {
    var key = resolveNavKey(pathname);
    document.querySelectorAll(".sidebar-nav .nav-link, .mobile-dock .dock-item[href]").forEach(function (link) {
      var href = link.getAttribute("href") || "";
      var linkPath = href.split("?")[0].split("#")[0];
      if (linkPath.length > 1 && linkPath.charAt(linkPath.length - 1) === "/") {
        linkPath = linkPath.slice(0, -1);
      }
      var linkKey = resolveNavKey(linkPath);
      link.classList.toggle("is-active", linkKey === key);
    });
  }

  /* ── Smooth Panel Reveal Helper ── */
  function animatePanelReveal(el) {
    if (!el) return;
    el.classList.remove("panel-enter");
    void el.offsetWidth;
    el.classList.add("panel-enter");
  }

  /* ── Persist <details data-key="..."> ── */
  function initAccordions(root) {
    var scope = root && root.querySelectorAll ? root : document;
    scope.querySelectorAll("details[data-key]").forEach(function (el) {
      if (el.dataset.bound === "1") return;
      el.dataset.bound = "1";
      var key = "midas_details_" + el.getAttribute("data-key");
      try {
        var saved = localStorage.getItem(key);
        if (saved === "1") el.open = true;
        else if (saved === "0") el.open = false;
      } catch (e) {}
      el.addEventListener("toggle", function () {
        try {
          localStorage.setItem(key, el.open ? "1" : "0");
        } catch (e) {}
      });
    });
  }

  function initDetailsPersistence() {
    initAccordions(document);
  }

  /* ── Single Reusable Modal (<dialog id="midas-modal">) ── */
  function getModal() {
    return document.getElementById("midas-modal");
  }

  function openModal(html, title) {
    var dialog = getModal();
    if (!dialog) return;
    var body = dialog.querySelector("#midas-modal-body") || dialog.querySelector(".modal-body");
    var titleEl = dialog.querySelector("#midas-modal-title");
    if (titleEl && title) titleEl.textContent = title;
    if (body && typeof html === "string") {
      body.innerHTML = html;
      if (window.htmx && typeof window.htmx.process === "function") {
        window.htmx.process(body);
      }
    }
    if (typeof dialog.showModal === "function" && !dialog.open) {
      dialog.showModal();
    } else {
      dialog.setAttribute("open", "");
    }
  }

  function closeModal() {
    var dialog = getModal();
    if (!dialog) return;
    if (typeof dialog.close === "function" && dialog.open) {
      dialog.close();
    } else {
      dialog.removeAttribute("open");
    }
  }

  /* ── Command Palette (Ctrl+K / /) ── */
  var paletteTimer = null;

  function openPalette() {
    var dialog = document.getElementById("midas-palette");
    if (!dialog) return;
    if (typeof dialog.showModal === "function" && !dialog.open) {
      dialog.showModal();
    } else {
      dialog.setAttribute("open", "");
    }
    var input = dialog.querySelector("#palette-input");
    if (input) {
      input.focus();
      input.select();
      fetchPaletteResults(input.value || "");
    }
  }

  function closePalette() {
    var dialog = document.getElementById("midas-palette");
    if (!dialog) return;
    if (typeof dialog.close === "function" && dialog.open) {
      dialog.close();
    } else {
      dialog.removeAttribute("open");
    }
  }

  function fetchPaletteResults(q) {
    var container = document.getElementById("palette-results");
    if (!container) return;
    var url = "/api/paleta?q=" + encodeURIComponent(q || "");
    apiFetch(url)
      .then(function (res) { return res.ok ? res.text() : ""; })
      .then(function (html) {
        if (html) {
          container.innerHTML = html;
          if (window.htmx && typeof window.htmx.process === "function") {
            window.htmx.process(container);
          }
        }
      })
      .catch(function () {});
  }

  /* ── Toasts & Undo (8s countdown) ── */
  function showToast(message, opts) {
    var container = document.getElementById("toasts");
    if (!container) return;
    var options = opts || {};
    var type = options.type || "info";
    var duration = options.undo ? 8000 : (options.duration || 4000);

    var toast = document.createElement("div");
    toast.className = "toast toast--" + type;
    toast.setAttribute("role", "status");

    var textSpan = document.createElement("span");
    textSpan.className = "toast-msg";
    textSpan.textContent = message;
    toast.appendChild(textSpan);

    if (options.undo && options.undo.kind && options.undo.id) {
      var undoBtn = document.createElement("button");
      undoBtn.type = "button";
      undoBtn.className = "toast-undo";
      undoBtn.textContent = "Deshacer";
      undoBtn.addEventListener("click", function () {
        undoBtn.disabled = true;
        apiFetch(
          "/api/undo/" + encodeURIComponent(options.undo.kind) + "/" + encodeURIComponent(options.undo.id),
          { method: "POST" }
        )
          .then(function (res) {
            if (res.ok) {
              toast.remove();
              showToast("Acción deshecha", { type: "success" });
              setTimeout(function () { window.location.reload(); }, 450);
            } else {
              undoBtn.disabled = false;
              showToast("No se pudo deshacer", { type: "error" });
            }
          })
          .catch(function () {
            undoBtn.disabled = false;
            showToast("Error de conexión", { type: "error" });
          });
      });
      toast.appendChild(undoBtn);
    }

    var closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.className = "toast-close";
    closeBtn.setAttribute("aria-label", "Cerrar");
    closeBtn.textContent = "×";
    closeBtn.addEventListener("click", function () { toast.remove(); });
    toast.appendChild(closeBtn);

    if (options.undo) {
      var bar = document.createElement("div");
      bar.className = "toast-progress";
      bar.style.animationDuration = duration + "ms";
      toast.appendChild(bar);
    }

    container.appendChild(toast);
    setTimeout(function () {
      toast.classList.add("is-leaving");
      setTimeout(function () { toast.remove(); }, 250);
    }, duration);
  }

  /* ── Module Presets (Bienvenida / Ajustes) ── */
  function applyModulePreset(presetName) {
    var preset = MODULE_PRESETS[presetName];
    if (!preset) return;
    Object.keys(preset).forEach(function (key) {
      var input = document.querySelector('input[type="checkbox"][name="mod_' + key + '"], input[type="checkbox"][data-module="' + key + '"]');
      if (input) input.checked = !!preset[key];
    });
    document.querySelectorAll("[data-module-preset]").forEach(function (btn) {
      btn.classList.toggle("is-active", btn.getAttribute("data-module-preset") === presetName);
    });
  }

  /* ── Tabs (Bienvenida / Ajustes) ── */
  function initTabs(root) {
    var scope = root && root.querySelectorAll ? root : document;
    scope.querySelectorAll("[data-tabs]").forEach(function (group) {
      var buttons = group.querySelectorAll("[data-tab-target]");
      var panels = group.querySelectorAll("[data-tab-panel]");
      buttons.forEach(function (btn) {
        if (btn.dataset.bound === "1") return;
        btn.dataset.bound = "1";
        btn.addEventListener("click", function () {
          var target = btn.getAttribute("data-tab-target");
          buttons.forEach(function (b) {
            var active = b === btn;
            b.classList.toggle("is-active", active);
            b.setAttribute("aria-selected", active ? "true" : "false");
          });
          panels.forEach(function (p) {
            var active = p.getAttribute("data-tab-panel") === target;
            p.hidden = !active;
            p.classList.toggle("is-active", active);
            if (active) animatePanelReveal(p);
          });
        });
      });
    });
  }

  /* ── Global Click Delegation ── */
  function initClicks() {
    document.addEventListener("click", function (ev) {
      var themeBtn = ev.target.closest("[data-set-theme]");
      if (themeBtn) {
        ev.preventDefault();
        setTheme(themeBtn.getAttribute("data-set-theme"), true);
        closePopovers();
        return;
      }

      var textSizeBtn = ev.target.closest("[data-set-text-size]");
      if (textSizeBtn) {
        ev.preventDefault();
        setTextSize(textSizeBtn.getAttribute("data-set-text-size"), true);
        return;
      }

      var popBtn = ev.target.closest("[data-popover-target]");
      if (popBtn) {
        ev.preventDefault();
        ev.stopPropagation();
        togglePopover(popBtn);
        return;
      }

      var actionEl = ev.target.closest("[data-action]");
      if (actionEl) {
        var action = actionEl.getAttribute("data-action");
        if (action === "toggle-privacy") {
          ev.preventDefault();
          togglePrivacy();
          return;
        }
        if (action === "toggle-sidebar") {
          ev.preventDefault();
          toggleSidebar();
          return;
        }
        if (action === "open-palette") {
          ev.preventDefault();
          closePopovers();
          openPalette();
          return;
        }
        if (action === "close-palette") {
          ev.preventDefault();
          closePalette();
          return;
        }
        if (action === "close-modal") {
          ev.preventDefault();
          closeModal();
          return;
        }
        if (action === "open-modal-url") {
          ev.preventDefault();
          var url = actionEl.getAttribute("data-url") || actionEl.getAttribute("href");
          var title = actionEl.getAttribute("data-modal-title") || "";
          if (url) {
            apiFetch(url)
              .then(function (r) { return r.text(); })
              .then(function (html) { openModal(html, title); })
              .catch(function () { showToast("No se pudo abrir el formulario", { type: "error" }); });
          }
          return;
        }
        if (action === "refresh-prices") {
          ev.preventDefault();
          actionEl.classList.add("is-loading");
          actionEl.disabled = true;
          apiFetch("/api/precios/actualizar", { method: "POST" })
            .then(function (r) {
              if (r.ok) {
                showToast("Cotizaciones actualizadas", { type: "success" });
                setTimeout(function () { window.location.reload(); }, 600);
              } else {
                showToast("No se pudieron actualizar las cotizaciones", { type: "warning" });
              }
            })
            .catch(function () {
              showToast("Error de red al actualizar cotizaciones", { type: "error" });
            })
            .finally(function () {
              actionEl.classList.remove("is-loading");
              actionEl.disabled = false;
            });
          return;
        }
        if (action === "toggle-currency") {
          ev.preventDefault();
          var next = actionEl.getAttribute("data-next-currency") || "USD";
          apiFetch("/api/preferencias/moneda", {
            method: "POST",
            headers: { "Content-Type": "application/x-www-form-urlencoded" },
            body: "currency=" + encodeURIComponent(next)
          })
            .then(function () { window.location.reload(); })
            .catch(function () { showToast("Error al cambiar divisa", { type: "error" }); });
          return;
        }
        if (action === "test-byok") {
          ev.preventDefault();
          var endpoint = actionEl.getAttribute("data-endpoint");
          var outId = actionEl.getAttribute("data-output");
          var outEl = outId ? document.getElementById(outId) : null;
          if (!endpoint) return;
          actionEl.disabled = true;
          if (outEl) outEl.textContent = "Probando...";
          apiFetch(endpoint, { method: "POST" })
            .then(function (r) { return r.json().catch(function () { return { ok: r.ok, message: r.statusText }; }); })
            .then(function (data) {
              var ok = !!(data && data.ok);
              var msg = (data && data.message) || (ok ? "Conexión correcta" : "Error de prueba");
              if (outEl) {
                outEl.textContent = msg;
                outEl.className = "test-status " + (ok ? "is-ok" : "is-err");
              }
              showToast(msg, { type: ok ? "success" : "error" });
            })
            .catch(function () {
              if (outEl) {
                outEl.textContent = "Error de conexión";
                outEl.className = "test-status is-err";
              }
            })
            .finally(function () { actionEl.disabled = false; });
          return;
        }
        if (action === "print-page") {
          ev.preventDefault();
          window.print();
          return;
        }
        if (action === "tab-next") {
          ev.preventDefault();
          var nextTab = actionEl.getAttribute("data-tab-target");
          if (nextTab) {
            var btn = document.querySelector('[data-tab-target="' + nextTab + '"]');
            if (btn) btn.click();
          }
          return;
        }
        if (action === "copy-text") {
          ev.preventDefault();
          var txt = actionEl.getAttribute("data-copy") || "";
          if (navigator.clipboard && txt) {
            navigator.clipboard.writeText(txt).then(function () {
              showToast("Copiado al portapapeles", { type: "success" });
            });
          }
          return;
        }
      }

      var presetBtn = ev.target.closest("[data-module-preset]");
      if (presetBtn) {
        ev.preventDefault();
        applyModulePreset(presetBtn.getAttribute("data-module-preset"));
        return;
      }

      var quickNav = ev.target.closest("[data-close-popover]");
      if (quickNav) closePopovers();

      if (!ev.target.closest(".popover") && !ev.target.closest(".mobile-drawer")) {
        closePopovers();
      }
    });

    /* Close native <dialog> when clicking backdrop */
    document.querySelectorAll("dialog.midas-dialog").forEach(function (dlg) {
      dlg.addEventListener("click", function (ev) {
        if (ev.target === dlg) dlg.close();
      });
    });

    /* Convenience id buttons */
    var btnRefresh = document.getElementById("btn-refresh-prices");
    if (btnRefresh && !btnRefresh.hasAttribute("data-action")) {
      btnRefresh.setAttribute("data-action", "refresh-prices");
    }
    var btnCurrency = document.getElementById("btn-currency");
    if (btnCurrency && !btnCurrency.hasAttribute("data-action")) {
      btnCurrency.setAttribute("data-action", "toggle-currency");
    }
  }

  /* ── Keyboard Shortcuts ── */
  function initKeyboard() {
    document.addEventListener("keydown", function (ev) {
      var tag = (ev.target && ev.target.tagName) ? ev.target.tagName.toLowerCase() : "";
      var isEditable = tag === "input" || tag === "textarea" || tag === "select" || (ev.target && ev.target.isContentEditable);

      if ((ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === "k") {
        ev.preventDefault();
        openPalette();
        return;
      }
      if (ev.key === "Escape") {
        closePopovers();
        closePalette();
        return;
      }
      if (!isEditable && !ev.ctrlKey && !ev.metaKey && !ev.altKey) {
        if (ev.key === "/") {
          ev.preventDefault();
          openPalette();
          return;
        }
        if (ev.key.toLowerCase() === "p") {
          ev.preventDefault();
          togglePrivacy();
        }
      }
    });

    var paletteInput = document.getElementById("palette-input");
    if (paletteInput) {
      paletteInput.addEventListener("input", function () {
        clearTimeout(paletteTimer);
        var q = paletteInput.value;
        paletteTimer = setTimeout(function () { fetchPaletteResults(q); }, 140);
      });
    }
  }

  /* ── HTMX Integration (CSRF + Progress + Modal + Nav Sync + Toast Events) ── */
  function isProgressTarget(target) {
    if (!target) return false;
    return target.id === "midas-workspace" || target.id === "evolution-card";
  }

  function setNavProgress(loading) {
    var bar = document.getElementById("midas-nav-progress");
    if (bar) bar.classList.toggle("is-loading", !!loading);
  }

  function initHtmx() {
    document.body.addEventListener("htmx:configRequest", function (ev) {
      var token = getCsrfToken();
      if (token) ev.detail.headers["X-CSRF-Token"] = token;
    });

    document.body.addEventListener("htmx:beforeRequest", function (ev) {
      var target = ev.detail && ev.detail.target;
      if (isProgressTarget(target)) setNavProgress(true);
    });

    document.body.addEventListener("htmx:afterRequest", function (ev) {
      var target = ev.detail && ev.detail.target;
      if (isProgressTarget(target)) setNavProgress(false);
    });

    function refreshAfterHtmx(ev) {
      var target = ev.detail && ev.detail.target;
      if (ev.type === "htmx:afterSwap" && target && target.id === "midas-modal-body") {
        openModal(null, null);
      }
      closePopovers();
      syncActiveNav(window.location.pathname);
      initTabs(document);
      initAccordions(document);
      initAssetsPage();
      initUpdatesCard();
      syncTextSizeButtons();
      if (window.MidasCharts && typeof window.MidasCharts.renderAll === "function") {
        window.MidasCharts.renderAll(document, false);
      }
      if (window.MidasHeatmap && typeof window.MidasHeatmap.renderAll === "function") {
        window.MidasHeatmap.renderAll(document, false);
      }
    }

    document.body.addEventListener("htmx:afterSwap", refreshAfterHtmx);
    document.body.addEventListener("htmx:afterSettle", refreshAfterHtmx);

    document.body.addEventListener("htmx:pushedIntoHistory", function () {
      syncActiveNav(window.location.pathname);
    });
    document.body.addEventListener("htmx:historyRestore", function () {
      syncActiveNav(window.location.pathname);
      initTabs(document);
      initAccordions(document);
      initAssetsPage();
      initUpdatesCard();
      syncTextSizeButtons();
    });
    window.addEventListener("popstate", function () {
      syncActiveNav(window.location.pathname);
    });

    /* Server-rendered flash toast from data-toast on body or elements */
    document.querySelectorAll("[data-flash-toast]").forEach(function (el) {
      var msg = el.getAttribute("data-flash-toast");
      var kind = el.getAttribute("data-undo-kind");
      var id = el.getAttribute("data-undo-id");
      var type = el.getAttribute("data-toast-type") || "info";
      if (msg) {
        showToast(msg, {
          type: type,
          undo: kind && id ? { kind: kind, id: id } : null
        });
      }
    });
  }

  /* ── Activos View Toggle (Tarjetas / Tabla) & Filter Chips ── */
  function setAssetsView(view) {
    var cards = document.getElementById("assets-view-cards");
    var table = document.getElementById("assets-view-table");
    if (!cards || !table) return;
    var mode = view === "table" ? "table" : "cards";
    cards.classList.toggle("is-hidden", mode === "table");
    table.classList.toggle("is-hidden", mode !== "table");
    animatePanelReveal(mode === "table" ? table : cards);
    document.querySelectorAll("[data-view-toggle]").forEach(function (btn) {
      var active = btn.getAttribute("data-view-toggle") === mode;
      btn.classList.toggle("is-active", active);
      btn.setAttribute("aria-pressed", active ? "true" : "false");
    });
    try {
      localStorage.setItem("midas_assets_view", mode);
    } catch (e) {}
  }

  function filterAssetsByType(type) {
    var filterVal = type || "";
    document.querySelectorAll("[data-asset-filter-chips] [data-filter-type]").forEach(function (chip) {
      chip.classList.toggle("is-active", (chip.getAttribute("data-filter-type") || "") === filterVal);
    });
    document.querySelectorAll("[data-asset-item]").forEach(function (el) {
      var itemType = el.getAttribute("data-asset-type") || "";
      var show = !filterVal || itemType === filterVal;
      el.classList.toggle("is-hidden", !show);
    });
    document.querySelectorAll("[data-asset-group]").forEach(function (group) {
      var visible = group.querySelectorAll("[data-asset-item]:not(.is-hidden)").length;
      group.classList.toggle("is-hidden", visible === 0);
    });
  }

  function initAssetsPage() {
    if (document.getElementById("assets-view-cards")) {
      try {
        var saved = localStorage.getItem("midas_assets_view");
        if (saved === "table" || saved === "cards") setAssetsView(saved);
      } catch (e) {}
    }
    if (document.body.dataset.assetsBound === "1") return;
    document.body.dataset.assetsBound = "1";
    document.addEventListener("click", function (ev) {
      var toggleBtn = ev.target.closest("[data-view-toggle]");
      if (toggleBtn) {
        ev.preventDefault();
        setAssetsView(toggleBtn.getAttribute("data-view-toggle"));
        return;
      }
      var chipBtn = ev.target.closest("[data-asset-filter-chips] [data-filter-type]");
      if (chipBtn) {
        ev.preventDefault();
        filterAssetsByType(chipBtn.getAttribute("data-filter-type"));
      }
    });
  }

  function initAssetsControls() {
    initAssetsPage();
  }

  /* ── Auto-Updater Card (Ajustes) ── */
  var updatePollTimer = null;

  function renderUpdateState(data) {
    if (!data || typeof data !== "object") return;
    var badge = document.getElementById("update-status-badge");
    var text = document.getElementById("update-status-text");
    var btnCheck = document.getElementById("btn-check-updates");
    var btnApply = document.getElementById("btn-apply-update");
    var linkGithub = document.getElementById("link-update-github");
    var toggleAuto = document.getElementById("toggle-auto-updates");

    var status = data.status || "idle";
    var latest = data.latest_version || "";
    var current = data.current_version || "";
    var canSelf = !!data.can_self_update;

    if (linkGithub && data.release_url) {
      linkGithub.setAttribute("href", data.release_url);
    }
    if (toggleAuto && typeof data.auto_check === "boolean") {
      toggleAuto.checked = data.auto_check;
    }

    var badgeText = "Listo";
    var msgText = "Comprueba nuevas versiones oficiales en GitHub Releases.";
    if (status === "checking") {
      badgeText = "Buscando…";
      msgText = "Consultando GitHub Releases…";
    } else if (status === "up_to_date") {
      badgeText = "Al día";
      msgText = current ? ("Tienes la última versión disponible (v" + current + ").") : "Tienes la última versión disponible.";
    } else if (status === "available") {
      badgeText = "Disponible";
      if (canSelf) {
        msgText = "Nueva versión disponible: v" + latest + ". Lista para descargar y verificar (SHA-256).";
      } else {
        msgText = "Nueva versión disponible: v" + latest + ". Descárgala desde GitHub Releases.";
      }
    } else if (status === "downloading") {
      badgeText = "Descargando…";
      msgText = "Descargando y verificando la firma SHA-256 de v" + latest + "…";
    } else if (status === "restarting") {
      badgeText = "Reiniciando…";
      msgText = "Actualización aplicada. Reiniciando Midas…";
    } else if (status === "error") {
      badgeText = "Error";
      msgText = data.error || "No se pudo comprobar las actualizaciones.";
    }

    if (badge) badge.textContent = badgeText;
    if (text) text.textContent = msgText;
    if (btnCheck) {
      btnCheck.disabled = (status === "checking" || status === "downloading" || status === "restarting");
    }
    if (btnApply) {
      btnApply.hidden = !(status === "available" && canSelf);
      btnApply.disabled = (status === "downloading" || status === "restarting");
    }

    if (status === "checking" || status === "downloading") {
      if (!updatePollTimer) {
        updatePollTimer = setTimeout(function () {
          updatePollTimer = null;
          fetchUpdateStatus(false);
        }, 1200);
      }
    } else if (updatePollTimer) {
      clearTimeout(updatePollTimer);
      updatePollTimer = null;
    }
  }

  function fetchUpdateStatus(allowAutoCheck) {
    return apiFetch("/api/actualizaciones/estado")
      .then(function (r) { return r.ok ? r.json() : null; })
      .then(function (data) {
        if (!data) return;
        renderUpdateState(data);
        if (allowAutoCheck && data.auto_check === true) {
          var alreadyChecked = false;
          try {
            alreadyChecked = sessionStorage.getItem("midas_auto_checked") === "1";
          } catch (e) {}
          if (!alreadyChecked) {
            try {
              sessionStorage.setItem("midas_auto_checked", "1");
            } catch (e) {}
            apiFetch("/api/actualizaciones/buscar", { method: "POST" })
              .then(function (r) { return r.ok ? r.json() : null; })
              .then(function (nextData) { if (nextData) renderUpdateState(nextData); })
              .catch(function () {});
          }
        }
      })
      .catch(function () {});
  }

  function initUpdatesCard() {
    var card = document.getElementById("updates-card");
    if (!card) return;

    var btnCheck = document.getElementById("btn-check-updates");
    if (btnCheck && btnCheck.dataset.bound !== "1") {
      btnCheck.dataset.bound = "1";
      btnCheck.addEventListener("click", function () {
        btnCheck.disabled = true;
        apiFetch("/api/actualizaciones/buscar", { method: "POST" })
          .then(function (r) { return r.ok ? r.json() : null; })
          .then(function (data) { if (data) renderUpdateState(data); })
          .catch(function () {
            showToast("Error al buscar actualizaciones", { type: "error" });
            btnCheck.disabled = false;
          });
      });
    }

    var toggleAuto = document.getElementById("toggle-auto-updates");
    if (toggleAuto && toggleAuto.dataset.bound !== "1") {
      toggleAuto.dataset.bound = "1";
      toggleAuto.addEventListener("change", function () {
        apiFetch("/api/actualizaciones/config", {
          method: "POST",
          headers: { "Content-Type": "application/json" },
          body: JSON.stringify({ auto_check: !!toggleAuto.checked })
        })
          .then(function (r) { return r.ok ? r.json() : null; })
          .then(function (data) { if (data) renderUpdateState(data); })
          .catch(function () {
            showToast("No se pudo guardar la preferencia", { type: "error" });
          });
      });
    }

    var btnApply = document.getElementById("btn-apply-update");
    if (btnApply && btnApply.dataset.bound !== "1") {
      btnApply.dataset.bound = "1";
      btnApply.addEventListener("click", function () {
        btnApply.disabled = true;
        apiFetch("/api/actualizaciones/aplicar", { method: "POST" })
          .then(function (r) {
            return r.json().catch(function () { return null; }).then(function (data) {
              return { ok: r.ok, data: data };
            });
          })
          .then(function (res) {
            if (!res.ok) {
              var msg = (res.data && res.data.error) || "No se pudo iniciar la actualización";
              showToast(msg, { type: "error" });
              btnApply.disabled = false;
              return;
            }
            if (res.data) renderUpdateState(res.data);
          })
          .catch(function () {
            showToast("Error de red al aplicar la actualización", { type: "error" });
            btnApply.disabled = false;
          });
      });
    }

    fetchUpdateStatus(true);
  }

  function init() {
    var currentTheme = document.documentElement.getAttribute("data-theme") || "midnight-blue";
    document.querySelectorAll("[data-set-theme]").forEach(function (btn) {
      var active = btn.getAttribute("data-set-theme") === currentTheme;
      btn.classList.toggle("is-active", active);
      btn.setAttribute("aria-pressed", active ? "true" : "false");
    });
    syncTextSizeButtons();

    window.addEventListener("storage", function (ev) {
      if (ev.key === "midas_text_size") {
        var nextSize = ev.newValue && VALID_TEXT_SIZES[ev.newValue] ? ev.newValue : "normal";
        setTextSize(nextSize, false);
      }
    });

    /* Keep confirm forms non-inline */
    document.addEventListener("submit", function (ev) {
      var msg = ev.target && ev.target.getAttribute && ev.target.getAttribute("data-confirm");
      if (msg && !window.confirm(msg)) {
        ev.preventDefault();
      }
    });

    initDetailsPersistence();
    initTabs();
    initClicks();
    initAssetsControls();
    initUpdatesCard();
    initKeyboard();
    initHtmx();
  }

  window.MidasApp = {
    setTheme: setTheme,
    setTextSize: setTextSize,
    togglePrivacy: togglePrivacy,
    openModal: openModal,
    closeModal: closeModal,
    openPalette: openPalette,
    showToast: showToast,
    apiFetch: apiFetch
  };

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", init);
  } else {
    init();
  }
})();
