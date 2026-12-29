/* Midas — charts.js (theme-aware Chart.js renderer, zero inline scripts) */
(function () {
  "use strict";

  var instances = new WeakMap();

  function cssVar(name, fallback) {
    var val = getComputedStyle(document.documentElement).getPropertyValue(name);
    return val ? val.trim() || fallback : fallback;
  }

  function hexOrRgba(color, alpha) {
    if (!color) return "rgba(79, 142, 247, " + alpha + ")";
    color = color.trim();
    if (color.charAt(0) === "#") {
      var hex = color.slice(1);
      if (hex.length === 3) {
        hex = hex[0] + hex[0] + hex[1] + hex[1] + hex[2] + hex[2];
      }
      var r = parseInt(hex.slice(0, 2), 16);
      var g = parseInt(hex.slice(2, 4), 16);
      var b = parseInt(hex.slice(4, 6), 16);
      if (!isNaN(r) && !isNaN(g) && !isNaN(b)) {
        return "rgba(" + r + ", " + g + ", " + b + ", " + alpha + ")";
      }
    }
    return color;
  }

  function readChartConfig(canvas) {
    var inlineJson = canvas.getAttribute("data-chart-json");
    if (inlineJson) {
      try {
        return JSON.parse(inlineJson);
      } catch (e) {
        return null;
      }
    }
    var id = canvas.id;
    if (id) {
      var script = document.querySelector('script[type="application/json"][data-chart-for="' + id + '"]');
      if (script && script.textContent) {
        try {
          var raw = script.textContent
            .replace(/&quot;/g, '"')
            .replace(/&#x27;|&#39;/g, "'")
            .replace(/&lt;/g, "<")
            .replace(/&gt;/g, ">")
            .replace(/&amp;/g, "&");
          return JSON.parse(raw);
        } catch (e) {
          return null;
        }
      }
    }
    return null;
  }

  function applyThemeDefaults(config, isSparkline) {
    var textMuted = cssVar("--text-muted", "#98a6bd");
    var border = cssVar("--border", "rgba(255,255,255,0.08)");
    var surface = cssVar("--card", cssVar("--surface", "#111520"));
    var text = cssVar("--text", "#eef2f8");
    var accent = cssVar("--accent", "#4f8ef7");
    var green = cssVar("--green", "#34d399");
    var red = cssVar("--red", "#f87171");
    var amber = cssVar("--amber", "#fbbf24");
    var palette = [accent, green, amber, red, "#a78bfa", "#38bdf8", "#fb7185", "#94a3b8"];

    var cfg = JSON.parse(JSON.stringify(config));
    cfg.options = cfg.options || {};
    cfg.options.responsive = cfg.options.responsive !== false;
    cfg.options.maintainAspectRatio = cfg.options.maintainAspectRatio === true;

    var isReducedMotion =
      document.documentElement.classList.contains("reduced-motion") ||
      (window.matchMedia && window.matchMedia("(prefers-reduced-motion: reduce)").matches);
    cfg.options.animation = isReducedMotion ? false : { duration: 320, easing: "easeOutQuart" };

    cfg.options.plugins = cfg.options.plugins || {};

    if (isSparkline) {
      cfg.type = "line";
      cfg.options.plugins.legend = { display: false };
      cfg.options.plugins.tooltip = {
        enabled: true,
        backgroundColor: surface,
        titleColor: text,
        bodyColor: text,
        borderColor: border,
        borderWidth: 1,
        padding: 8,
        cornerRadius: 8,
        displayColors: false
      };
      cfg.options.scales = {
        x: { display: false },
        y: { display: false }
      };
      cfg.options.elements = {
        point: { radius: 0, hoverRadius: 4 },
        line: { tension: 0.35, borderWidth: 2.2 }
      };
    } else {
      cfg.options.plugins.legend = Object.assign(
        { labels: { color: textMuted, boxWidth: 10, padding: 12 } },
        cfg.options.plugins.legend || {}
      );
      if (cfg.options.plugins.legend.labels) {
        cfg.options.plugins.legend.labels.color = textMuted;
      }
      cfg.options.plugins.tooltip = Object.assign(
        {
          backgroundColor: surface,
          titleColor: text,
          bodyColor: text,
          borderColor: border,
          borderWidth: 1,
          padding: 10,
          cornerRadius: 10
        },
        cfg.options.plugins.tooltip || {}
      );

      if (cfg.type === "doughnut" || cfg.type === "pie") {
        if (cfg.type === "doughnut" && !cfg.options.cutout) {
          cfg.options.cutout = "66%";
        }
        if (!cfg.options.plugins.legend.position) {
          cfg.options.plugins.legend.position = "bottom";
        }
      } else {
        cfg.options.scales = cfg.options.scales || {};
        ["x", "y"].forEach(function (axis) {
          cfg.options.scales[axis] = cfg.options.scales[axis] || {};
          cfg.options.scales[axis].ticks = Object.assign(
            { color: textMuted },
            cfg.options.scales[axis].ticks || {}
          );
          cfg.options.scales[axis].ticks.color = textMuted;
          cfg.options.scales[axis].grid = Object.assign(
            { color: axis === "x" ? "transparent" : border },
            cfg.options.scales[axis].grid || {}
          );
          if (axis === "y") cfg.options.scales[axis].grid.color = border;
        });
      }
    }

    if (cfg.data && Array.isArray(cfg.data.datasets)) {
      cfg.data.datasets.forEach(function (ds, idx) {
        if (isSparkline) {
          ds.borderColor = accent;
          ds.backgroundColor = hexOrRgba(accent, 0.16);
          ds.fill = true;
          ds.tension = 0.35;
          ds.pointRadius = 0;
          return;
        }
        if (!ds.borderColor) {
          ds.borderColor = (cfg.type === "doughnut" || cfg.type === "pie")
            ? surface
            : palette[idx % palette.length];
        }
        if (!ds.backgroundColor) {
          if (cfg.type === "doughnut" || cfg.type === "pie") {
            ds.backgroundColor = palette;
            ds.borderWidth = 2;
          } else if (cfg.type === "line") {
            ds.backgroundColor = hexOrRgba(palette[idx % palette.length], 0.14);
          } else {
            ds.backgroundColor = palette[idx % palette.length];
          }
        }
        if (cfg.type === "bar" && typeof ds.borderRadius === "undefined") {
          ds.borderRadius = 6;
        }
      });
    }

    return cfg;
  }

  function renderCanvas(canvas, force) {
    if (typeof window.Chart !== "function") return;
    var existing = typeof window.Chart.getChart === "function" ? window.Chart.getChart(canvas) : null;
    if (!force && existing) return;

    var raw = readChartConfig(canvas);
    if (!raw || !raw.data) return;

    var prev = instances.get(canvas);
    if (prev) {
      prev.destroy();
      instances.delete(canvas);
    }
    if (existing && existing !== prev) {
      existing.destroy();
    }

    var isSparkline = canvas.getAttribute("data-sparkline") === "true";
    var cfg = applyThemeDefaults(raw, isSparkline);
    try {
      var chart = new window.Chart(canvas.getContext("2d"), cfg);
      instances.set(canvas, chart);
    } catch (e) {
      /* ignore invalid chart config */
    }
  }

  function renderAll(scope, force) {
    var root = scope && typeof scope.querySelectorAll === "function" ? scope : document;
    var canvases = root.querySelectorAll("canvas[data-chart-json], canvas[data-chart]");
    var shouldForce = Boolean(force);
    canvases.forEach(function (canvas) {
      renderCanvas(canvas, shouldForce);
    });
  }

  window.MidasCharts = { renderAll: renderAll };

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", function () { renderAll(document, false); });
  } else {
    renderAll(document, false);
  }

  document.addEventListener("midas:theme-change", function () {
    renderAll(document, true);
  });

  document.addEventListener("htmx:afterSettle", function () {
    requestAnimationFrame(function () { renderAll(document, false); });
  });

  document.addEventListener("htmx:afterSwap", function () {
    requestAnimationFrame(function () { renderAll(document, false); });
  });
})();
