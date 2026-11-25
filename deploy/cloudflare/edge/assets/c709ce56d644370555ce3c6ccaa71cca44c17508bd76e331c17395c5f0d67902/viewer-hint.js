// The one thing a static document can know before it paints: whether a session may exist.
//
// Every static page ships the signed-out chip because it has no account to render. Without this script a signed-in
// visitor sees "Sign in" on every navigation and then watches it turn into the gear - a flicker that says the site
// does not know who is reading it. The hint cookie is readable and carries nothing but "a session exists", so the
// chip is hidden here, before the first paint, and `viewer.js` reveals the real one when `/v1/me` answers. A
// signed-out visitor has no hint, so nothing is hidden and nothing waits.
(() => {
  const hinted = document.cookie
    .split(";")
    .some((pair) => pair.trim().split("=")[0] === "decay_viewer");
  if (hinted) {
    document.documentElement.dataset.viewer = "pending";
  }
})();
