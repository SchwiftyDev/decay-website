// Fill the account slot a static page ships signed out.
//
// A static document cannot know who is reading it. The `decay_viewer` hint cookie is the one cheap thing it can know -
// it says "a session exists" and carries nothing else - so an anonymous visitor costs no request and a signed-in one
// costs exactly one `/v1/me`. The endpoint is the authority: a refusal leaves the signed-out chip in place.
//
// What it draws is what the origin renders: The Exchange, then the gear menu. The name is not in the bar, because the
// bar is navigation and a name is not a destination; it belongs in the menu, beside the account links it labels.
(() => {
  // `viewer-hint.js` hid the signed-out chip before paint when a session exists. Reveal again as soon as the answer
  // is in - or after three seconds, so a broken origin leaves the honest signed-out chip rather than an empty slot.
  const reveal = () => {
    delete document.documentElement.dataset.viewer;
  };
  window.setTimeout(reveal, 3000);

  const hinted = document.cookie
    .split(";")
    .some((pair) => pair.trim().split("=")[0] === "decay_viewer");
  const slot = document.querySelector(".topbar__account");
  if (!hinted || !slot) {
    reveal();
    return;
  }

  const GEAR =
    '<svg class="icon-button__icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.6" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" focusable="false"><path d="M18.34 10.18L20.47 10.51L20.47 13.49L18.34 13.82L16.75 16.58L17.53 18.59L14.94 20.08L13.60 18.40L10.40 18.40L9.06 20.08L6.47 18.59L7.25 16.58L5.66 13.82L3.53 13.49L3.53 10.51L5.66 10.18L7.25 7.42L6.47 5.41L9.06 3.92L10.40 5.60L13.60 5.60L14.94 3.92L17.53 5.41L16.75 7.42z"/><circle cx="12" cy="12" r="2.8"/></svg>';

  const link = (href, text, className) => {
    const anchor = document.createElement("a");
    anchor.className = className || "topbar__link";
    anchor.href = href;
    anchor.textContent = text;
    return anchor;
  };

  fetch("/v1/me", {
    headers: { accept: "application/json" },
    credentials: "same-origin",
  })
    .then((response) => (response.ok ? response.json() : null))
    .then((me) => {
      if (!me) {
        reveal();
        return;
      }

      const menu = document.createElement("div");
      menu.className = "settings-menu";

      const button = document.createElement("button");
      button.className = "icon-button";
      button.type = "button";
      button.setAttribute("popovertarget", "settings-menu");
      button.setAttribute("aria-label", "Settings");
      button.innerHTML = GEAR;

      const panel = document.createElement("div");
      panel.id = "settings-menu";
      panel.className = "settings-menu__panel";
      panel.setAttribute("popover", "");

      const name = me.display_name || me.handle;
      if (name) {
        const label = document.createElement("p");
        label.className = "settings-menu__name";
        label.textContent = name;
        panel.append(label);
      }

      const row = (href, text) => link(href, text, "settings-menu__item");
      panel.append(
        row("/transactions", "Debucks"),
        row("/store", "Buy Debucks"),
        row("/settings", "Settings"),
        row("/signout", "Sign out"),
      );

      menu.append(button, panel);
      slot.replaceChildren(link("/exchange", "The Exchange"), menu);
      reveal();
    })
    .catch(() => {
      reveal();
    });
})();
