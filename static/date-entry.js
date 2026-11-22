/* Space moves through a date field's segments instead of typing a space. */
(() => {
  for (const field of document.querySelectorAll(".datefield")) {
    const parts = [...field.querySelectorAll(".datefield__part")];
    parts.forEach((part, index) => {
      part.addEventListener("keydown", (event) => {
        if (
          event.key !== " " ||
          event.repeat ||
          event.isComposing ||
          event.altKey ||
          event.ctrlKey ||
          event.metaKey
        ) {
          return;
        }
        event.preventDefault();
        const next = parts[index + 1];
        if (next) {
          next.focus();
          next.select();
        }
      });
    });
  }
})();
