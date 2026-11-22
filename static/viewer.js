// Fill the account slot a static page ships signed out.
//
// The top bar on the edge pages is one definition for everybody: Sign in and Sign up, because a static document cannot
// know who is reading it. The `decay_viewer` hint cookie is the one thing it can know cheaply - it says "a session
// exists" and carries nothing else - so an anonymous visitor costs no request and a signed-in one costs exactly one
// `/v1/me`. The endpoint is the authority: a refusal leaves the signed-out chip in place.
(() => {
  const hinted = document.cookie
    .split(";")
    .some((pair) => pair.trim().split("=")[0] === "decay_viewer");
  const slot = document.querySelector(".topbar__account");
  if (!hinted || !slot) {
    return;
  }

  const link = (href, text, cta) => {
    const anchor = document.createElement("a");
    anchor.className = cta ? "topbar__link topbar__link--cta" : "topbar__link";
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
        return;
      }
      const name = me.display_name || me.handle || "Account";
      slot.replaceChildren(link("/settings", name), link("/signout", "Sign out", true));
    })
    .catch(() => {});
})();
