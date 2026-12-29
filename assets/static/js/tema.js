(function () {
  var VALID_THEMES = {
    "midnight-blue": true,
    "midas-dark": true,
    "oled-black": true,
    "nordic-slate": true,
    "vintage-light": true,
    "olympus-light": true,
    "clean-light": true
  };
  var THEME_COLORS = {
    "midnight-blue": "#080a0f",
    "midas-dark": "#140b05",
    "oled-black": "#000000",
    "nordic-slate": "#1e232b",
    "vintage-light": "#ece2ca",
    "olympus-light": "#f6f4ee",
    "clean-light": "#f6f7f9"
  };

  try {
    var root = document.documentElement;
    var serverTheme = root.getAttribute("data-theme") || "midnight-blue";
    var savedTheme = localStorage.getItem("midas_theme");
    var theme = savedTheme && VALID_THEMES[savedTheme] ? savedTheme : (VALID_THEMES[serverTheme] ? serverTheme : "midnight-blue");
    root.setAttribute("data-theme", theme);

    var meta = document.querySelector('meta[name="theme-color"]');
    if (meta && THEME_COLORS[theme]) {
      meta.setAttribute("content", THEME_COLORS[theme]);
    }

    if (localStorage.getItem("midas_privacy") === "1") {
      root.classList.add("privacy");
    }
    if (localStorage.getItem("midas_privacy_pct") === "1") {
      root.classList.add("privacy-keep-pct");
    }
    if (localStorage.getItem("midas_sidebar_collapsed") === "1") {
      root.classList.add("sidebar-collapsed");
    }
    if (localStorage.getItem("midas_reduced_motion") === "1") {
      root.classList.add("reduced-motion");
    }

    var textSize = localStorage.getItem("midas_text_size");
    if (textSize === "normal" || textSize === "large" || textSize === "very-large") {
      root.setAttribute("data-text-size", textSize);
    }
  } catch (e) {
    /* ignore storage errors in restricted contexts */
  }
})();
