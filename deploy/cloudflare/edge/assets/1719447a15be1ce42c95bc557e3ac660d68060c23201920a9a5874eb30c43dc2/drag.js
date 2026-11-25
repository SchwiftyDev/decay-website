/* Pointer drag and arrow steps for horizontal and vertical rails, projecting
   a flick's velocity and snapping to the nearest row or card on release. The
   axis comes from data-drag ("x" by default, "y" for lists). Touch keeps
   native scrolling and CSS scroll snapping; this file only adds mouse and pen
   dragging on top. */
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
    /* Grid rails still report flex-direction: row, so only a real flex row
       (the friends column on short viewports) overrides the declared axis. */
    const isRow = () => {
      const style = getComputedStyle(rail);
      return style.display.includes("flex") && style.flexDirection === "row";
    };
    let vertical = declared && !isRow();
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
      const next = declared && !isRow();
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
        samples: [{ position: position(), time: performance.now() }],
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
      const scroll = clamp(drag.origin - delta, 0, extent());
      place(scroll);
      /* Match the carousels' 100ms sample window, so a flick projects the
         distance the pointer was actually moving when it was released. */
      const now = performance.now();
      drag.samples.push({ position: scroll, time: now });
      while (drag.samples.length > 2 && now - drag.samples[0].time > 100) {
        drag.samples.shift();
      }
    });
    const release = (event, canceled = false) => {
      if (!drag || event.pointerId !== drag.id) return;
      const active = drag;
      drag = null;
      if (rail.hasPointerCapture(active.id)) rail.releasePointerCapture(active.id);
      root.classList.remove("is-dragging");
      if (!active.moved) return;
      if (!canceled) swallowed = true;
      window.setTimeout(() => {
        swallowed = false;
      }, 0);

      /* Both axes use the carousels' release physics: speed over the last
         100ms projects 150ms ahead before snapping, so a vertical flick
         carries like a horizontal one instead of stopping at the next row. */
      const first = active.samples[0];
      const last = active.samples[active.samples.length - 1];
      const elapsed = last.time - first.time;
      const speed =
        canceled || active.samples.length < 2 || elapsed <= 0
          ? 0
          : (last.position - first.position) / elapsed;
      const current = position();
      const maximum = extent();
      const projected = clamp(current + speed * 150, 0, maximum);
      const list = stops();
      let snap = list.reduce(
        (nearest, stop) =>
          Math.abs(stop - projected) < Math.abs(nearest - projected) ? stop : nearest,
        list[0] ?? 0,
      );
      /* A quick flick that projects back onto its starting row should still
         advance one stop, rather than feeling clamped. */
      if (Math.abs(speed) > 0.35 && Math.abs(snap - current) < 1) {
        if (speed > 0) {
          snap = list.find((stop) => stop > current + 1) ?? maximum;
        } else {
          const before = list.filter((stop) => stop < current - 1);
          snap = before.length > 0 ? before[before.length - 1] : 0;
        }
      }
      animate(snap);
    };
    rail.addEventListener("pointerup", (event) => release(event));
    rail.addEventListener("pointercancel", (event) => release(event, true));
    rail.addEventListener("lostpointercapture", (event) => release(event, true));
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
