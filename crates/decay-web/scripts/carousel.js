// Readable source for ../static/carousel.js.
// Build from website/: npx terser crates/decay-web/scripts/carousel.js --compress --mangle --format comments=false -o static/carousel.js
(() => {
  "use strict";

  const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
  const clamp = (value, minimum, maximum) => Math.min(Math.max(value, minimum), maximum);

  document.querySelectorAll("[data-carousel]").forEach((carousel) => {
    const rail = carousel.querySelector("[data-carousel-rail]");
    const previous = carousel.querySelector("[data-carousel-previous]");
    const next = carousel.querySelector("[data-carousel-next]");
    if (
      !(rail instanceof HTMLElement) ||
      !(previous instanceof HTMLButtonElement) ||
      !(next instanceof HTMLButtonElement)
    ) {
      return;
    }

    const items = [...rail.children];
    if (items.length === 0) {
      return;
    }

    let frame = 0;
    let target = rail.scrollLeft;
    let animating = false;
    let drag = null;
    let suppressClick = false;

    const limit = () => Math.max(0, rail.scrollWidth - rail.clientWidth);

    const update = () => {
      const maximum = limit();
      previous.disabled = rail.scrollLeft <= 1;
      next.disabled = maximum <= 1 || rail.scrollLeft >= maximum - 1;
    };

    const positions = () => {
      const left = rail.getBoundingClientRect().left;
      return items.map((item) =>
        clamp(rail.scrollLeft + item.getBoundingClientRect().left - left, 0, limit()),
      );
    };

    const cancelAnimation = () => {
      if (frame !== 0) {
        cancelAnimationFrame(frame);
      }
      frame = 0;
      animating = false;
      carousel.classList.remove("carousel--moving");
      target = rail.scrollLeft;
    };

    const animateTo = (value) => {
      if (frame !== 0) {
        cancelAnimationFrame(frame);
      }
      target = clamp(value, 0, limit());
      const start = rail.scrollLeft;
      const distance = target - start;

      if (reduceMotion.matches || Math.abs(distance) < 1) {
        frame = 0;
        animating = false;
        carousel.classList.remove("carousel--moving");
        rail.scrollLeft = target;
        update();
        return;
      }

      carousel.classList.add("carousel--moving");
      animating = true;
      const started = performance.now();

      const tick = (now) => {
        const progress = Math.min(1, (now - started) / 200);
        rail.scrollLeft = start + distance * (1 - (1 - progress) ** 3);
        if (progress < 1) {
          frame = requestAnimationFrame(tick);
          return;
        }
        frame = 0;
        animating = false;
        rail.scrollLeft = target;
        carousel.classList.remove("carousel--moving");
        update();
      };

      frame = requestAnimationFrame(tick);
    };

    const step = (direction) => {
      const stops = positions();
      if (stops.length === 0) {
        return;
      }
      const base = animating ? target : rail.scrollLeft;
      if (direction > 0) {
        target = stops.find((stop) => stop > base + 1) ?? limit();
      } else {
        const before = stops.filter((stop) => stop < base - 1);
        target = before.length > 0 ? before[before.length - 1] : 0;
      }
      animateTo(target);
    };

    const finishDrag = (event, canceled) => {
      const active = drag;
      if (!active || event.pointerId !== active.id) {
        return;
      }
      drag = null;
      if (!active.moving) {
        return;
      }

      if (rail.hasPointerCapture(active.id)) {
        rail.releasePointerCapture(active.id);
      }
      if (!canceled) {
        suppressClick = true;
      }

      const samples = active.samples;
      const first = samples[0];
      const last = samples[samples.length - 1];
      const elapsed = last.time - first.time;
      const speed =
        canceled || samples.length < 2 || elapsed <= 0
          ? 0
          : (last.scroll - first.scroll) / elapsed;
      const projected = clamp(rail.scrollLeft + speed * 150, 0, limit());
      const stops = positions();
      let snap = stops.reduce(
        (nearest, stop) =>
          Math.abs(stop - projected) < Math.abs(nearest - projected) ? stop : nearest,
        stops[0] ?? 0,
      );

      if (Math.abs(speed) > 0.35 && Math.abs(snap - rail.scrollLeft) < 1) {
        if (speed > 0) {
          snap = stops.find((stop) => stop > rail.scrollLeft + 1) ?? limit();
        } else {
          const before = stops.filter((stop) => stop < rail.scrollLeft - 1);
          snap = before.length > 0 ? before[before.length - 1] : 0;
        }
      }

      animateTo(snap);
      carousel.classList.remove("carousel--dragging");
    };

    previous.addEventListener("click", () => step(-1));
    next.addEventListener("click", () => step(1));

    rail.addEventListener(
      "scroll",
      () => {
        if (!animating) {
          target = rail.scrollLeft;
        }
        update();
      },
      { passive: true },
    );

    rail.addEventListener("dragstart", (event) => event.preventDefault());

    rail.addEventListener("pointerdown", (event) => {
      if (event.pointerType === "touch" || event.button !== 0) {
        return;
      }
      suppressClick = false;
      cancelAnimation();
      drag = {
        id: event.pointerId,
        x: event.clientX,
        y: event.clientY,
        scroll: rail.scrollLeft,
        moving: false,
        samples: [{ scroll: rail.scrollLeft, time: performance.now() }],
      };
    });

    rail.addEventListener("pointermove", (event) => {
      if (!drag || event.pointerId !== drag.id) {
        return;
      }

      const deltaX = event.clientX - drag.x;
      const deltaY = event.clientY - drag.y;
      if (!drag.moving) {
        if (Math.abs(deltaX) < 8) {
          return;
        }
        if (Math.abs(deltaX) <= Math.abs(deltaY) * 1.2) {
          drag = null;
          return;
        }
        drag.moving = true;
        rail.setPointerCapture(event.pointerId);
        carousel.classList.add("carousel--dragging");
      }

      event.preventDefault();
      const scroll = clamp(drag.scroll - deltaX, 0, limit());
      rail.scrollLeft = scroll;

      const now = performance.now();
      drag.samples.push({ scroll, time: now });
      while (drag.samples.length > 2 && now - drag.samples[0].time > 100) {
        drag.samples.shift();
      }
    });

    rail.addEventListener("pointerup", (event) => finishDrag(event, false));
    rail.addEventListener("pointercancel", (event) => finishDrag(event, true));
    rail.addEventListener("lostpointercapture", (event) => finishDrag(event, true));

    rail.addEventListener(
      "click",
      (event) => {
        if (!suppressClick) {
          return;
        }
        suppressClick = false;
        event.preventDefault();
        event.stopImmediatePropagation();
      },
      true,
    );

    window.addEventListener("resize", update, { passive: true });

    carousel.classList.add("carousel--enhanced");
    update();
  });

  document.querySelectorAll("[data-friends-list]").forEach((list) => {
    const request = list.querySelector("[data-friends-request]");
    if (!request) {
      return;
    }

    const items = [...list.children];
    const friends = items.filter((item) => item !== request);

    const update = () => {
      list.classList.remove("friends__list--enhanced");
      items.forEach((item) => {
        item.hidden = false;
      });
      if (friends.length === 0) {
        return;
      }

      const gap = Number.parseFloat(getComputedStyle(list).columnGap) || 0;
      const compact = window.matchMedia("(max-width: 56rem)").matches;
      const width = Math.max(friends[0].getBoundingClientRect().width, compact ? 80 : 0);
      if (!width) {
        return;
      }

      const slots = Math.max(
        1,
        Math.floor((list.getBoundingClientRect().width + gap) / (width + gap)),
      );
      friends.forEach((friend, index) => {
        friend.hidden = index >= slots - 1;
      });
      list.classList.add("friends__list--enhanced");
    };

    update();
    window.addEventListener("resize", update, { passive: true });
  });

  document.querySelectorAll("[data-profile-bio]").forEach((bio) => {
    const edit = document.querySelector("[data-profile-edit]");
    const text = bio.querySelector("[data-bio-text]");
    const toolbar = bio.querySelector("[data-bio-toolbar]");
    const count = bio.querySelector("[data-bio-count]");
    const picker = bio.querySelector("[data-bio-font-picker]");
    const fontLabel = bio.querySelector("[data-bio-font-label]");
    if (!edit || !text || !toolbar || !count || !picker || !fontLabel) {
      return;
    }

    const limit = Number(text.dataset.bioLimit) || 300;
    const empty = text.dataset.bioEmpty ?? "";
    const countTemplate = count.dataset.bioCountTemplate ?? "{count} / {max}";
    const commands = [...toolbar.querySelectorAll("[data-bio-command]")];
    const alignments = [...toolbar.querySelectorAll("[data-bio-align]")];
    const fonts = [...toolbar.querySelectorAll("[data-bio-font-key]")];
    let editing = false;

    document.execCommand("styleWithCSS", false, false);

    const selectionInside = () => {
      const selection = document.getSelection();
      return !!selection?.anchorNode && text.contains(selection.anchorNode);
    };

    const syncCount = () => {
      const content = text.innerText.replace(/\n+$/, "");
      const length = [...content].length;
      count.textContent = countTemplate
        .replace("{count}", String(length))
        .replace("{max}", String(limit));
      count.toggleAttribute("data-over", length > limit);
    };

    const syncTools = () => {
      if (!editing) {
        return;
      }
      const active = selectionInside();
      commands.forEach((button) => {
        const command = button.dataset.bioCommand;
        button.setAttribute(
          "aria-pressed",
          active && document.queryCommandState(command) ? "true" : "false",
        );
      });
    };


    const focusText = () => text.focus({ preventScroll: true });

    const setEditing = (next) => {
      editing = next;
      bio.classList.toggle("profile__bio--editing", next);
      bio.closest(".profile")?.classList.toggle("profile--editing", next);
      toolbar.hidden = !next;
      text.contentEditable = next ? "true" : "false";
      text.dataset.placeholder = empty;
      edit.textContent = next ? edit.dataset.confirmLabel : edit.dataset.editLabel;

      if (next) {
        syncCount();
        syncTools();
        return;
      }

      picker.open = false;
      if (!text.textContent.trim()) {
        text.innerHTML = "";
      }
      text.blur();
      edit.focus({ preventScroll: true });
      syncCount();
    };

    edit.addEventListener("click", () => setEditing(!editing));

    toolbar.addEventListener("mousedown", (event) => {
      if (event.target.closest?.("button")) {
        event.preventDefault();
      }
    });

    toolbar.addEventListener("click", (event) => {
      const button = event.target.closest?.("button");
      if (!button || !editing) {
        return;
      }
      if (button.dataset.bioFontKey) {
        text.dataset.bioFont = button.dataset.bioFontKey;
        fonts.forEach((item) => {
          item.setAttribute("aria-pressed", item === button);
        });
        fontLabel.textContent = button.firstElementChild.textContent;
        fontLabel.dataset.bioFont = button.dataset.bioFontKey;
        picker.open = false;
        focusText();
        return;
      }
      if (button.dataset.bioAlign) {
        text.dataset.bioAlign = button.dataset.bioAlign;
        alignments.forEach((item) => {
          item.setAttribute("aria-pressed", item === button);
        });
        focusText();
        return;
      }
      focusText();
      document.execCommand(button.dataset.bioCommand, false);
      syncTools();
      syncCount();
    });


    document.addEventListener("pointerdown", (event) => {
      if (picker.open && !picker.contains(event.target)) {
        picker.open = false;
      }
    });

    text.addEventListener("paste", (event) => {
      event.preventDefault();
      focusText();
      const pasted = event.clipboardData?.getData("text/plain") ?? "";
      document.execCommand("insertText", false, pasted);
    });

    text.addEventListener("input", () => {
      syncCount();
      syncTools();
    });

    text.addEventListener("keyup", syncTools);
    text.addEventListener("mouseup", syncTools);
    text.addEventListener("focus", syncTools);
    syncCount();
  });

  document.querySelectorAll("[data-profile-select]").forEach((select) => {
    const menu = select.querySelector("[popover]");
    const value = select.querySelector("[data-profile-select-value]");
    const options = Array.from(menu.querySelectorAll("input[type=radio]"));
    let typed = "";
    let typedTimer;

    menu.addEventListener("toggle", (event) => {
      if (event.newState !== "open") {
        return;
      }
      typed = "";
      const checked = options.find((option) => option.checked) ?? options[0];
      checked?.focus({ preventScroll: true });
      checked?.closest("label")?.scrollIntoView({ block: "nearest" });
    });

    menu.addEventListener("change", (event) => {
      value.textContent = event.target.value;
    });

    menu.addEventListener("keydown", (event) => {
      if (event.key === "Enter") {
        event.preventDefault();
        menu.hidePopover();
        return;
      }
      if (
        (event.key === " " && typed === "") ||
        event.key.length !== 1 ||
        event.ctrlKey ||
        event.metaKey ||
        event.altKey
      ) {
        return;
      }
      typed += event.key.toLowerCase();
      clearTimeout(typedTimer);
      typedTimer = setTimeout(() => {
        typed = "";
      }, 800);
      let match = options.find((option) =>
        option.value.toLowerCase().startsWith(typed),
      );
      if (!match) {
        typed = event.key.toLowerCase();
        match = options.find((option) =>
          option.value.toLowerCase().startsWith(typed),
        );
      }
      if (!match) {
        return;
      }
      event.preventDefault();
      match.checked = true;
      match.dispatchEvent(new Event("change", { bubbles: true }));
      match.focus({ preventScroll: true });
      match.scrollIntoView({ block: "nearest" });
    });

    menu.addEventListener("click", (event) => {
      if (event.target.closest("label")) {
        menu.hidePopover();
      }
    });
  });

  const list = document.querySelector("[data-recommended-list]");
  const section = list?.closest(".recommended");
  if (!(list instanceof HTMLElement) || !(section instanceof HTMLElement)) {
    return;
  }

  const total = Number(list.dataset.recommendedTotal) || 0;
  const feed = list.dataset.recommendedFeed;
  const status = section.querySelector("[data-recommended-status]");
  const sentinel = section.querySelector("[data-recommended-sentinel]");
  const more = section.querySelector("[data-recommended-more]");
  const statusTemplate = list.dataset.recommendedStatusTemplate ?? "";
  const errorMessage = list.dataset.recommendedError ?? "";
  let shown = list.querySelectorAll("[data-recommended-item]").length;
  let loading = false;
  let complete = shown >= total;

  const announce = () => {
    if (status instanceof HTMLElement) {
      status.textContent = statusTemplate
        .replace("{shown}", String(shown))
        .replace("{total}", String(total));
    }
  };

  const finish = () => {
    complete = true;
    observer?.disconnect();
    sentinel?.remove();
    if (more instanceof HTMLElement) {
      more.hidden = true;
    }
  };

  const load = () => {
    if (loading || complete || !feed) {
      return;
    }
    loading = true;
    list.setAttribute("aria-busy", "true");
    if (more instanceof HTMLElement) {
      more.hidden = true;
    }

    fetch(`${feed}?offset=${shown}`, {
      headers: { Accept: "text/html" },
      credentials: "same-origin",
    })
      .then((response) => {
        if (!response.ok) {
          throw new Error("Recommended feed request failed");
        }
        return response.text();
      })
      .then((markup) => {
        const template = document.createElement("template");
        template.innerHTML = markup;
        const added = template.content.querySelectorAll("[data-recommended-item]");
        if (added.length === 0) {
          finish();
          return;
        }
        shown += added.length;
        list.append(template.content);
        announce();
        if (shown >= total) {
          finish();
        } else {
          observer?.observe(sentinel);
        }
      })
      .catch(() => {
        observer?.disconnect();
        if (status instanceof HTMLElement) {
          status.textContent = errorMessage;
        }
        if (more instanceof HTMLElement) {
          more.hidden = false;
        }
      })
      .finally(() => {
        loading = false;
        list.removeAttribute("aria-busy");
      });
  };

  let observer = null;
  if ("IntersectionObserver" in window && sentinel) {
    observer = new IntersectionObserver(
      (entries) => {
        if (entries.some((entry) => entry.isIntersecting)) {
          load();
        }
      },
      { rootMargin: "600px 0px" },
    );
    observer.observe(sentinel);
  } else if (more instanceof HTMLElement) {
    more.hidden = false;
  }

  more?.addEventListener("click", load);

  if (complete) {
    finish();
  } else if (shown > 0) {
    announce();
  }
})();

// Search is on every page, including pages with no carousel or Recommended
// wall, so its binder lives outside the carousel IIFE and its early return.
document.querySelectorAll("form[data-search]").forEach((form) => {
  const input = form.querySelector(".search__input");
  const clear = form.querySelector("[data-search-clear]");

  if (!(input instanceof HTMLInputElement) || !(clear instanceof HTMLButtonElement)) {
    return;
  }

  clear.addEventListener("click", () => {
    input.value = "";
    input.focus();
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });

  input.addEventListener("keydown", (event) => {
    if (event.key !== "Escape" || !input.value) {
      return;
    }
    event.preventDefault();
    clear.click();
  });
});

document.addEventListener("keydown", (event) => {
  if (
    event.key !== "/" ||
    event.defaultPrevented ||
    event.ctrlKey ||
    event.metaKey ||
    event.altKey
  ) {
    return;
  }

  const target = event.target;
  if (
    target instanceof HTMLElement &&
    (target.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName))
  ) {
    return;
  }

  const input =
    document.querySelector("main .search__input") ||
    document.querySelector(".topbar .search__input");
  if (!(input instanceof HTMLInputElement)) {
    return;
  }

  event.preventDefault();
  input.focus();
});

// The bio-font picker is a native <details>. Native disclosure has no
// outside-click or Escape dismissal, so supply the same close behaviour the
// popover-based dropdowns already get.
document.querySelectorAll("details[data-bio-font-picker]").forEach((picker) => {
  const summary = picker.querySelector("summary");
  if (!(summary instanceof HTMLElement)) {
    return;
  }

  document.addEventListener("pointerdown", (event) => {
    if (picker.open && !picker.contains(event.target)) {
      picker.open = false;
    }
  });

  document.addEventListener("keydown", (event) => {
    if (event.key !== "Escape" || !picker.open) {
      return;
    }
    event.preventDefault();
    picker.open = false;
    summary.focus();
  });
});
