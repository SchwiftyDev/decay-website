/* Pointer drag and arrow steps for horizontal and vertical rails, snapping to
   the nearest row or card on release. The axis comes from data-drag ("x" by
   default, "y" for lists). Touch keeps native scrolling and CSS scroll
   snapping; this file only adds mouse and pen dragging on top. */
(() => {
  "use strict";

  const reduced = window.matchMedia("(prefers-reduced-motion: reduce)");
  const clamp = (value, low, high) => Math.min(Math.max(value, low), high);
  const containers = document.querySelectorAll("[data-drag]");

  containers.forEach((root) => {
    const rail = root.querySelector("[data-drag-rail]");
    if (!(rail instanceof HTMLElement)) return;

    /* Rows are links, so the browser would start a native link drag before
       this rail ever scrolls. Keep anchors and images out of that path. */
    rail.querySelectorAll("a, img").forEach((element) =>
      element.setAttribute("draggable", "false"),
    );
    rail.addEventListener("dragstart", (event) => event.preventDefault());

    /* The friends column is a row on short viewports, so follow the layout
       rather than the declared axis when deciding how to drag it. */
    const declared = (root.getAttribute("data-drag") || "x") === "y";
    let vertical = declared && getComputedStyle(rail).flexDirection !== "row";
    const previous = root.querySelector("[data-drag-previous]");
    const next = root.querySelector("[data-drag-next]");
    const position = () => (vertical ? rail.scrollTop : rail.scrollLeft);
    const place = (value) => {
      if (vertical) rail.scrollTop = value;
      else rail.scrollLeft = value;
    };
    const extent = () =>
      Math.max(
        0,
        vertical
          ? rail.scrollHeight - rail.clientHeight
          : rail.scrollWidth - rail.clientWidth,
      );
    const stops = () => {
      const box = rail.getBoundingClientRect();
      const base = vertical ? box.top : box.left;
      return Array.from(rail.children).map((child) => {
        const rect = child.getBoundingClientRect();
        const offset = vertical ? rect.top - base : rect.left - base;
        return clamp(position() + offset, 0, extent());
      });
    };
    const settle = () => {
      if (previous instanceof HTMLButtonElement) previous.disabled = position() <= 1;
      if (next instanceof HTMLButtonElement)
        next.disabled = extent() <= 1 || position() >= extent() - 1;
    };

    /* The market category list and the friends column switch between a row and
       a column at their breakpoints. Re-read the axis when the rail's box
       changes, or stepping keeps scrolling the direction it had at load. */
    const refreshAxis = () => {
      const next = declared && getComputedStyle(rail).flexDirection !== "row";
      if (next === vertical) return;
      vertical = next;
      settle();
    };

    let frame = 0;
    const animate = (target) => {
      cancelAnimationFrame(frame);
      root.classList.remove("is-moving");
      const destination = clamp(target, 0, extent());
      const from = position();
      const distance = destination - from;
      if (reduced.matches || Math.abs(distance) < 1) {
        place(destination);
        settle();
        return;
      }
      /* Same as the carousels' carousel--moving: snap is off while the step
         glides. A proximity snap lands every frame on a row start, which
         turned the 200ms ease into a single jump. */
      root.classList.add("is-moving");
      const start = performance.now();
      const step = (now) => {
        const t = Math.min(1, (now - start) / 200);
        place(from + distance * (1 - (1 - t) ** 3));
        if (t < 1) frame = requestAnimationFrame(step);
        else {
          frame = 0;
          place(destination);
          settle();
          root.classList.remove("is-moving");
        }
      };
      frame = requestAnimationFrame(step);
    };

    /* One click moves exactly one row (or one card, on a row). The step is
       read from the layout, so a click can never fall through to the rail's
       end when the stop list has not settled yet - that fallback turned a
       short list into a jump to the bottom. */
    const step = () => {
      const children = rail.children;
      if (!children.length) return 0;
      const first = children[0].getBoundingClientRect();
      if (children.length > 1) {
        const second = children[1].getBoundingClientRect();
        const distance = vertical ? second.top - first.top : second.left - first.left;
        if (distance > 0) return distance;
      }
      return vertical ? first.height : first.width;
    };
    const advance = (direction) => {
      const size = step();
      if (!(size > 0) || extent() <= 1) return;
      animate(position() + direction * size);
    };

    if (previous) previous.addEventListener("click", () => advance(-1));
    if (next) next.addEventListener("click", () => advance(1));
    rail.addEventListener("scroll", settle, { passive: true });
    rail.addEventListener("keydown", (event) => {
      const forward = vertical ? "ArrowDown" : "ArrowRight";
      const back = vertical ? "ArrowUp" : "ArrowLeft";
      if (event.key === forward) {
        event.preventDefault();
        advance(1);
      } else if (event.key === back) {
        event.preventDefault();
        advance(-1);
      }
    });

    let drag = null;
    let swallowed = false;
    rail.addEventListener("pointerdown", (event) => {
      if (event.pointerType === "touch" || event.button !== 0) return;
      drag = {
        id: event.pointerId,
        start: vertical ? event.clientY : event.clientX,
        origin: position(),
        moved: false,
      };
      rail.setPointerCapture(event.pointerId);
      root.classList.add("is-dragging");
    });
    rail.addEventListener("pointermove", (event) => {
      if (!drag || event.pointerId !== drag.id) return;
      const delta = (vertical ? event.clientY : event.clientX) - drag.start;
      if (!drag.moved && Math.abs(delta) > 8) drag.moved = true;
      if (!drag.moved) return;
      event.preventDefault();
      place(clamp(drag.origin - delta, 0, extent()));
    });
    const release = (event) => {
      if (!drag || event.pointerId !== drag.id) return;
      const moved = drag.moved;
      if (rail.hasPointerCapture(drag.id)) rail.releasePointerCapture(drag.id);
      drag = null;
      root.classList.remove("is-dragging");
      if (!moved) return;
      const list = stops();
      const nearest = list.reduce(
        (best, stop) => (Math.abs(stop - position()) < Math.abs(best - position()) ? stop : best),
        list[0] ?? 0,
      );
      animate(nearest);
      swallowed = true;
      window.setTimeout(() => {
        swallowed = false;
      }, 0);
    };
    rail.addEventListener("pointerup", release);
    rail.addEventListener("pointercancel", release);
    rail.addEventListener(
      "click",
      (event) => {
        if (!swallowed) return;
        event.preventDefault();
        event.stopPropagation();
      },
      true,
    );
    settle();
    if ("ResizeObserver" in window) new ResizeObserver(refreshAxis).observe(rail);
    else window.addEventListener("resize", refreshAxis, { passive: true });
  });
})();
