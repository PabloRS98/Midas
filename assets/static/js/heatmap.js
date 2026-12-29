/* Midas — heatmap.js (lightweight squarified treemap renderer) */
(function () {
  "use strict";

  function colorForChange(pct) {
    var v = Number(pct) || 0;
    if (v >= 3) return "var(--hm-up-3, #15803d)";
    if (v >= 1) return "var(--hm-up-2, #166534)";
    if (v > 0) return "var(--hm-up-1, #1e4d34)";
    if (v <= -3) return "var(--hm-dn-3, #b91c1c)";
    if (v <= -1) return "var(--hm-dn-2, #991b1b)";
    if (v < 0) return "var(--hm-dn-1, #5c2124)";
    return "var(--surface-2, #1a2030)";
  }

  function layoutRow(items, x, y, w, h, totalWeight, out) {
    if (!items.length || totalWeight <= 0 || w <= 0 || h <= 0) return;
    var horizontal = w >= h;
    var cursor = 0;

    if (items.length === 1) {
      out.push({ item: items[0], x: x, y: y, w: w, h: h });
      return;
    }

    var half = 0;
    var split = 0;
    var target = totalWeight / 2;
    for (var i = 0; i < items.length; i++) {
      half += items[i]._w;
      split = i + 1;
      if (half >= target) break;
    }
    if (split >= items.length) split = items.length - 1;

    var left = items.slice(0, split);
    var right = items.slice(split);
    var ratio = half / totalWeight;

    if (horizontal) {
      cursor = w * ratio;
      layoutRow(left, x, y, cursor, h, half, out);
      layoutRow(right, x + cursor, y, w - cursor, h, totalWeight - half, out);
    } else {
      cursor = h * ratio;
      layoutRow(left, x, y, w, cursor, half, out);
      layoutRow(right, x, y + cursor, w, h - cursor, totalWeight - half, out);
    }
  }

  function formatChange(pct) {
    var v = Number(pct) || 0;
    return (v >= 0 ? "+" : "") + v.toFixed(2).replace(".", ",") + "%";
  }

  function formatWeight(pct) {
    var v = Number(pct) || 0;
    return v.toFixed(1).replace(".", ",") + "%";
  }

  function closeDetail(el) {
    el.querySelectorAll(".heatmap-tile.is-selected").forEach(function (t) {
      t.classList.remove("is-selected");
      t.setAttribute("aria-expanded", "false");
    });
    var next = el.nextElementSibling;
    if (next && next.classList.contains("heatmap-detail")) {
      next.remove();
    }
  }

  function openDetail(el, tileBtn, item) {
    var alreadySelected = tileBtn.classList.contains("is-selected");
    closeDetail(el);
    if (alreadySelected) return;

    tileBtn.classList.add("is-selected");
    tileBtn.setAttribute("aria-expanded", "true");

    var panel = document.createElement("div");
    panel.className = "heatmap-detail";
    panel.setAttribute("role", "region");
    panel.setAttribute("aria-label", item.name);

    var header = document.createElement("div");
    header.className = "heatmap-detail-head";

    var titleWrap = document.createElement("div");
    titleWrap.className = "heatmap-detail-title";

    var nameEl = document.createElement("strong");
    nameEl.textContent = item.name;
    titleWrap.appendChild(nameEl);

    if (item.label && item.label !== item.name) {
      var badge = document.createElement("span");
      badge.className = "badge";
      badge.textContent = item.label;
      titleWrap.appendChild(badge);
    }

    var closeBtn = document.createElement("button");
    closeBtn.type = "button";
    closeBtn.className = "heatmap-detail-close";
    closeBtn.setAttribute("aria-label", "Cerrar detalle");
    closeBtn.textContent = "×";
    closeBtn.addEventListener("click", function () {
      closeDetail(el);
    });

    header.appendChild(titleWrap);
    header.appendChild(closeBtn);
    panel.appendChild(header);

    var grid = document.createElement("div");
    grid.className = "heatmap-detail-grid";

    var valBox = document.createElement("div");
    valBox.className = "heatmap-detail-metric";
    var valLabel = document.createElement("span");
    valLabel.className = "heatmap-detail-label";
    valLabel.textContent = "Valor";
    var valVal = document.createElement("strong");
    valVal.className = "num";
    valVal.setAttribute("data-money", "");
    valVal.textContent = item.value_fmt || (item.value.toFixed(2).replace(".", ",") + " €");
    valBox.appendChild(valLabel);
    valBox.appendChild(valVal);

    var wtBox = document.createElement("div");
    wtBox.className = "heatmap-detail-metric";
    var wtLabel = document.createElement("span");
    wtLabel.className = "heatmap-detail-label";
    wtLabel.textContent = "Peso";
    var wtVal = document.createElement("strong");
    wtVal.className = "num";
    wtVal.textContent = formatWeight(item.weight_pct);
    wtBox.appendChild(wtLabel);
    wtBox.appendChild(wtVal);

    var chBox = document.createElement("div");
    chBox.className = "heatmap-detail-metric";
    var chLabel = document.createElement("span");
    chLabel.className = "heatmap-detail-label";
    chLabel.textContent = "Rentabilidad";
    var chVal = document.createElement("strong");
    chVal.className = "num " + (item.change >= 0 ? "pos" : "neg");
    chVal.textContent = formatChange(item.change);
    chBox.appendChild(chLabel);
    chBox.appendChild(chVal);

    grid.appendChild(valBox);
    grid.appendChild(wtBox);
    grid.appendChild(chBox);
    panel.appendChild(grid);

    if (item.href) {
      var actions = document.createElement("div");
      actions.className = "heatmap-detail-actions";

      var link = document.createElement("a");
      link.className = "btn btn-sm";
      link.setAttribute("href", item.href);
      link.setAttribute("hx-get", item.href);
      link.setAttribute("hx-target", "#midas-workspace");
      link.setAttribute("hx-select", "#midas-workspace");
      link.setAttribute("hx-swap", "outerHTML swap:70ms settle:180ms");
      link.setAttribute("hx-push-url", "true");
      link.textContent = "Ver ficha";

      actions.appendChild(link);
      panel.appendChild(actions);
    }

    el.insertAdjacentElement("afterend", panel);

    if (window.htmx && typeof window.htmx.process === "function") {
      window.htmx.process(panel);
    }
  }

  function renderHeatmap(el) {
    var raw = el.getAttribute("data-items");
    if (!raw) return;
    var items;
    try {
      items = JSON.parse(raw);
    } catch (e) {
      return;
    }

    closeDetail(el);

    if (!Array.isArray(items) || items.length === 0) {
      el.textContent = "";
      var empty = document.createElement("div");
      empty.className = "empty-inline";
      empty.textContent = "Sin posiciones para mostrar en el mapa de calor.";
      el.appendChild(empty);
      return;
    }

    var totalAbs = items.reduce(function (acc, it) {
      return acc + Math.abs(Number(it.value || it.weight || 0));
    }, 0);

    var normalized = items
      .map(function (it) {
        var val = Number(it.value || it.weight || 0);
        var computedWeight = totalAbs > 0 ? Math.round((Math.abs(val) / totalAbs) * 1000) / 10 : 0;
        return {
          name: String(it.name || it.nombre || it.label || it.symbol || "—"),
          label: String(it.label || it.symbol || it.name || "—"),
          value: val,
          value_fmt: it.value_fmt ? String(it.value_fmt) : "",
          weight_pct: typeof it.weight_pct === "number" ? it.weight_pct : computedWeight,
          change: Number(it.change || it.pnl_pct || 0),
          href: it.href ? String(it.href) : "",
          _w: Math.max(0.01, Math.abs(val))
        };
      })
      .sort(function (a, b) { return b._w - a._w; });

    var total = normalized.reduce(function (acc, it) { return acc + it._w; }, 0);
    var rects = [];
    layoutRow(normalized, 0, 0, 100, 100, total, rects);

    el.textContent = "";
    el.classList.add("heatmap-stage");

    rects.forEach(function (r) {
      var item = r.item;
      var node = document.createElement("button");
      node.type = "button";
      node.className = "heatmap-tile";
      node.setAttribute("aria-expanded", "false");
      node.style.left = r.x.toFixed(2) + "%";
      node.style.top = r.y.toFixed(2) + "%";
      node.style.width = r.w.toFixed(2) + "%";
      node.style.height = r.h.toFixed(2) + "%";
      node.style.background = colorForChange(item.change);
      node.title = item.name + " · " + (item.change >= 0 ? "+" : "") + item.change.toFixed(2) + "%";

      var labelEl = document.createElement("span");
      labelEl.className = "hm-label";
      labelEl.textContent = item.label;
      node.appendChild(labelEl);

      if (r.w > 10 && r.h > 14) {
        var pctEl = document.createElement("span");
        pctEl.className = "hm-pct";
        pctEl.textContent = (item.change >= 0 ? "+" : "") + item.change.toFixed(1) + "%";
        node.appendChild(pctEl);
      }

      node.addEventListener("click", function () {
        openDetail(el, node, item);
      });

      el.appendChild(node);
    });
  }

  function renderAll(scope, force) {
    var root = scope && typeof scope.querySelectorAll === "function" ? scope : document;
    var shouldForce = Boolean(force);
    root.querySelectorAll("#heatmap, [data-heatmap]").forEach(function (el) {
      if (!shouldForce && el.querySelector(".heatmap-tile")) return;
      renderHeatmap(el);
    });
  }

  window.MidasHeatmap = { renderAll: renderAll };

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", function () { renderAll(document, false); });
  } else {
    renderAll(document, false);
  }

  document.addEventListener("htmx:afterSettle", function () {
    renderAll(document, false);
  });

  document.addEventListener("htmx:afterSwap", function () {
    renderAll(document, false);
  });
})();
