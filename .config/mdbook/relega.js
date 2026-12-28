/* Relega Documentation Enhancer for mdBook (Bilingual EN / RU):
 * - Branded sidebar header (logo, Bot API 10.5 badge, Atlas, GitHub, EN|RU switch)
 * - Clean Light/Dark toggle synced with mdBook theme persistence
 * - Topbar EN | RU language switcher preserving current page + hash
 * - Sticky right-hand "On this page" TOC with IntersectionObserver scroll-spy
 * - Prev/Next footer cards with real localized chapter titles
 * - Subtle language pills on fenced code blocks
 * - Click-to-zoom native <dialog> lightbox for architecture & process diagrams
 */
(function () {
  "use strict";

  const rootPath = typeof path_to_root === "string" ? path_to_root : "";
  const isRu = (document.documentElement.lang || "").toLowerCase().startsWith("ru");
  const siteRoot = isRu ? rootPath + "../" : rootPath;

  const I18N = isRu
    ? {
        onThisPage: "На этой странице",
        prev: "← Назад",
        next: "Далее →",
        prevFallback: "Назад",
        nextFallback: "Далее",
        atlas: "Атлас",
        atlasTitle: "Открыть интерактивный атлас архитектуры",
        toLight: "Светлая тема",
        toDark: "Тёмная тема",
        zoomHint: "Нажмите на схему, чтобы открыть крупнее",
        close: "Закрыть",
        langLabel: "Выбор языка",
      }
    : {
        onThisPage: "On this page",
        prev: "← Previous",
        next: "Next →",
        prevFallback: "Previous",
        nextFallback: "Next",
        atlas: "Atlas",
        atlasTitle: "Open Interactive Architecture Atlas",
        toLight: "Switch to light theme",
        toDark: "Switch to dark theme",
        zoomHint: "Click diagram to zoom",
        close: "Close",
        langLabel: "Language selector",
      };

  const SUN_SVG =
    '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><circle cx="12" cy="12" r="4"/><path d="M12 2v2m0 16v2M4.93 4.93l1.41 1.41m11.32 11.32 1.41 1.41M2 12h2m16 0h2M4.93 19.07l1.41-1.41m11.32-11.32 1.41-1.41"/></svg>';
  const MOON_SVG =
    '<svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79z"/></svg>';

  function currentRelPage() {
    const editionRoot = new URL(rootPath || "./", window.location.href).pathname;
    let rel = window.location.pathname;
    if (rel.startsWith(editionRoot)) {
      rel = rel.slice(editionRoot.length);
    } else {
      rel = rel.replace(/^\/+/, "");
    }
    if (!rel || rel.endsWith("/")) {
      rel = rel + "index.html";
    }
    return rel + window.location.hash;
  }

  function langUrls() {
    const rel = currentRelPage();
    return {
      en: siteRoot + rel,
      ru: siteRoot + "ru/" + rel,
    };
  }

  function buildLangSwitcher() {
    const urls = langUrls();
    const wrap = document.createElement("span");
    wrap.className = "relega-lang-switch";
    wrap.setAttribute("role", "group");
    wrap.setAttribute("aria-label", I18N.langLabel);

    const enLink = document.createElement("a");
    enLink.href = urls.en;
    enLink.textContent = "EN";
    enLink.hreflang = "en";
    if (!isRu) {
      enLink.className = "is-current";
      enLink.setAttribute("aria-current", "true");
    }

    const ruLink = document.createElement("a");
    ruLink.href = urls.ru;
    ruLink.textContent = "RU";
    ruLink.hreflang = "ru";
    if (isRu) {
      ruLink.className = "is-current";
      ruLink.setAttribute("aria-current", "true");
    }

    wrap.appendChild(enLink);
    wrap.appendChild(ruLink);
    return wrap;
  }

  function isDarkTheme() {
    const cl = document.documentElement.classList;
    return cl.contains("navy") || cl.contains("coal") || cl.contains("ayu");
  }

  function applyTheme(targetTheme) {
    const html = document.documentElement;
    ["light", "rust", "coal", "navy", "ayu"].forEach(function (name) {
      html.classList.remove(name);
    });
    html.classList.add(targetTheme);
    try {
      localStorage.setItem("mdbook-theme", targetTheme);
    } catch (_) {}

    const lightHl = document.getElementById("highlight-css");
    const darkHl = document.getElementById("tomorrow-night-css");
    const ayuHl = document.getElementById("ayu-highlight-css");
    if (lightHl && darkHl) {
      const dark = targetTheme === "navy";
      lightHl.disabled = dark;
      darkHl.disabled = !dark;
      if (ayuHl) ayuHl.disabled = true;
    }
    const meta = document.querySelector('meta[name="theme-color"]');
    if (meta) {
      meta.setAttribute("content", targetTheme === "navy" ? "#161c28" : "#ffffff");
    }
  }

  function installThemeToggle() {
    const leftButtons = document.querySelector("#menu-bar .left-buttons");
    if (!leftButtons) return;

    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "icon-button relega-theme-btn";

    function syncIcon() {
      const dark = isDarkTheme();
      btn.innerHTML = dark ? SUN_SVG : MOON_SVG;
      btn.title = dark ? I18N.toLight : I18N.toDark;
      btn.setAttribute("aria-label", btn.title);
    }

    btn.addEventListener("click", function () {
      applyTheme(isDarkTheme() ? "light" : "navy");
      syncIcon();
    });

    syncIcon();
    const searchToggle = document.getElementById("search-toggle");
    if (searchToggle && searchToggle.parentNode === leftButtons) {
      leftButtons.insertBefore(btn, searchToggle);
    } else {
      leftButtons.appendChild(btn);
    }
  }

  function upgradeTopBar() {
    const titleEl = document.querySelector("#menu-bar .menu-title");
    if (titleEl) {
      titleEl.innerHTML =
        '<a class="relega-top-brand" href="' +
        rootPath +
        'index.html"><img src="' +
        rootPath +
        'favicon.svg" alt="" width="22" height="22"><span>Relega</span></a>';
    }

    const rightButtons = document.querySelector("#menu-bar .right-buttons");
    if (rightButtons) {
      const atlasLink = document.createElement("a");
      atlasLink.href = siteRoot + "atlas/index.html";
      atlasLink.className = "relega-topbar-pill";
      atlasLink.title = I18N.atlasTitle;
      atlasLink.innerHTML =
        '<svg viewBox="0 0 24 24" width="14" height="14" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polygon points="1 6 1 22 8 18 16 22 23 18 23 2 16 6 8 2 1 6"/><line x1="8" y1="2" x2="8" y2="18"/><line x1="16" y1="6" x2="16" y2="22"/></svg><span>' +
        I18N.atlas +
        "</span>";

      rightButtons.insertBefore(atlasLink, rightButtons.firstChild);
      rightButtons.insertBefore(buildLangSwitcher(), atlasLink);
    }
  }

  function installSidebarHeader() {
    const sidebar = document.getElementById("sidebar");
    if (!sidebar || sidebar.querySelector(".relega-sidebar-header")) return;

    const header = document.createElement("div");
    header.className = "relega-sidebar-header";
    header.innerHTML =
      '<div class="relega-brand-row">' +
      '  <a class="relega-brand-link" href="' +
      rootPath +
      'index.html">' +
      '    <img src="' +
      rootPath +
      'favicon.svg" alt="" width="28" height="28">' +
      "    <span>Relega</span>" +
      "  </a>" +
      '  <span class="relega-version-badge">Bot API 10.5</span>' +
      "</div>" +
      '<div class="relega-sidebar-shortcuts">' +
      '  <a href="' +
      siteRoot +
      'atlas/index.html">' +
      I18N.atlas +
      "</a>" +
      '  <a href="https://github.com/bondiano/relega" target="_blank" rel="noopener">GitHub</a>' +
      "</div>";

    const shortcuts = header.querySelector(".relega-sidebar-shortcuts");
    if (shortcuts) {
      shortcuts.appendChild(buildLangSwitcher());
    }

    sidebar.insertBefore(header, sidebar.firstChild);
  }

  function installRightToc() {
    const content = document.getElementById("content");
    const main = content ? content.querySelector("main") : null;
    if (!content || !main) return;

    const headings = Array.from(main.querySelectorAll("h2[id], h3[id]")).filter(
      function (h) {
        return h.id && h.textContent.trim().length > 0;
      }
    );
    if (headings.length < 2) return;

    const aside = document.createElement("aside");
    aside.className = "relega-toc";
    aside.setAttribute("aria-label", I18N.onThisPage);

    const title = document.createElement("div");
    title.className = "relega-toc-title";
    title.textContent = I18N.onThisPage;
    aside.appendChild(title);

    const ul = document.createElement("ul");
    const linksById = new Map();

    headings.forEach(function (h) {
      const li = document.createElement("li");
      li.className = h.tagName === "H3" ? "toc-h3" : "toc-h2";
      const a = document.createElement("a");
      a.href = "#" + h.id;
      a.textContent = h.textContent.trim();
      li.appendChild(a);
      ul.appendChild(li);
      linksById.set(h.id, a);
    });

    aside.appendChild(ul);
    content.appendChild(aside);
    document.body.classList.add("relega-has-toc");

    let currentId = headings[0].id;
    function setActive(id) {
      if (!id || !linksById.has(id)) return;
      linksById.forEach(function (el, key) {
        el.classList.toggle("is-active", key === id);
      });
      currentId = id;
    }

    setActive(currentId);

    if ("IntersectionObserver" in window) {
      const observer = new IntersectionObserver(
        function (entries) {
          entries.forEach(function (entry) {
            if (entry.isIntersecting) {
              setActive(entry.target.id);
            }
          });
        },
        { rootMargin: "-72px 0px -70% 0px", threshold: 0 }
      );
      headings.forEach(function (h) {
        observer.observe(h);
      });
    }
  }

  function installPagerCards() {
    const main = document.querySelector("#content main");
    if (!main) return;

    const prevAnchor = document.querySelector(".nav-wide-wrapper a.previous");
    const nextAnchor = document.querySelector(".nav-wide-wrapper a.next");
    if (!prevAnchor && !nextAnchor) return;

    const sidebarLinks = Array.from(document.querySelectorAll("#sidebar a[href]"));
    function titleForHref(href) {
      if (!href) return "";
      const targetUrl = new URL(href, window.location.href).pathname;
      const match = sidebarLinks.find(function (a) {
        return new URL(a.href, window.location.href).pathname === targetUrl;
      });
      return match ? match.textContent.trim() : "";
    }

    const pager = document.createElement("nav");
    pager.className = "relega-pager";
    pager.setAttribute("aria-label", "Chapter navigation");

    if (prevAnchor) {
      const a = document.createElement("a");
      a.className = "relega-pager-link relega-pager-link--prev";
      a.href = prevAnchor.getAttribute("href");
      a.rel = "prev";
      const label = titleForHref(a.href) || I18N.prevFallback;
      a.innerHTML =
        '<span class="relega-pager-dir">' +
        I18N.prev +
        '</span><span class="relega-pager-title"></span>';
      a.querySelector(".relega-pager-title").textContent = label;
      pager.appendChild(a);
    }

    if (nextAnchor) {
      const a = document.createElement("a");
      a.className = "relega-pager-link relega-pager-link--next";
      a.href = nextAnchor.getAttribute("href");
      a.rel = "next";
      const label = titleForHref(a.href) || I18N.nextFallback;
      a.innerHTML =
        '<span class="relega-pager-dir">' +
        I18N.next +
        '</span><span class="relega-pager-title"></span>';
      a.querySelector(".relega-pager-title").textContent = label;
      pager.appendChild(a);
    }

    main.appendChild(pager);
  }

  function installCodeLanguages() {
    const blocks = document.querySelectorAll("#content main pre > code");
    blocks.forEach(function (code) {
      const cls = Array.from(code.classList).find(function (c) {
        return c.startsWith("language-");
      });
      if (!cls) return;
      const lang = cls.replace("language-", "");
      if (!lang || lang === "text" || lang === "plaintext") return;
      const badge = document.createElement("span");
      badge.className = "relega-code-lang";
      badge.textContent = lang;
      code.parentElement.appendChild(badge);
    });
  }

  function installDiagramLightbox() {
    const diagrams = document.querySelectorAll('#content main img[src*="diagrams/"]');
    if (!diagrams.length || typeof HTMLDialogElement === "undefined") return;

    const dialog = document.createElement("dialog");
    dialog.className = "relega-lightbox";
    dialog.innerHTML =
      '<div class="relega-lightbox-bar">' +
      '  <span class="relega-lightbox-caption"></span>' +
      '  <button type="button" class="relega-lightbox-close" aria-label="' +
      I18N.close +
      '">×</button>' +
      "</div>" +
      '<div class="relega-lightbox-body"><img alt=""></div>';
    document.body.appendChild(dialog);

    const captionEl = dialog.querySelector(".relega-lightbox-caption");
    const zoomImg = dialog.querySelector(".relega-lightbox-body img");
    const closeBtn = dialog.querySelector(".relega-lightbox-close");

    closeBtn.addEventListener("click", function () {
      dialog.close();
    });
    dialog.addEventListener("click", function (ev) {
      if (ev.target === dialog) dialog.close();
    });

    diagrams.forEach(function (img) {
      img.title = img.title || I18N.zoomHint;
      img.addEventListener("click", function () {
        zoomImg.src = img.src;
        zoomImg.alt = img.alt || "";
        captionEl.textContent = img.alt || "";
        dialog.showModal();
      });
    });
  }

  function init() {
    installThemeToggle();
    upgradeTopBar();
    installSidebarHeader();
    installRightToc();
    installPagerCards();
    installCodeLanguages();
    installDiagramLightbox();
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", init);
  } else {
    init();
  }
})();
