// Keep a sender's dark palette when the reading canvas and most text already
// have dark backgrounds with readable foregrounds. Classify computed styles so
// inline CSS, stylesheet rules, inheritance and legacy table bgcolor all count.
(() => {
  const root = document.documentElement;
  const getBody = Object.getOwnPropertyDescriptor(Document.prototype, 'body')?.get ??
    Object.getOwnPropertyDescriptor(HTMLDocument.prototype, 'body')?.get;
  const getStyle = window.getComputedStyle.bind(window);
  const createTreeWalker = document.createTreeWalker.bind(document);
  const listenForResize = window.addEventListener.bind(window, 'resize');
  const darkLimit = 0.18;
  const nodeLimit = 8000;
  const originalDarkClass = 'mailx-original-dark';

  function readColor(value) {
    const match = /^rgba?\(([\d.]+),\s*([\d.]+),\s*([\d.]+)(?:,\s*([\d.]+))?\)$/.exec(value);
    return match && [+match[1], +match[2], +match[3], match[4] === undefined ? 1 : +match[4]];
  }

  function luminance([red, green, blue]) {
    const linear = (value) => {
      const channel = value / 255;
      return channel <= 0.04045 ? channel / 12.92 : ((channel + 0.055) / 1.055) ** 2.4;
    };
    return 0.2126 * linear(red) + 0.7152 * linear(green) + 0.0722 * linear(blue);
  }

  function isOriginallyDark(body, minCanvasWidth) {
    const styles = new WeakMap();
    const rootStyle = getStyle(root);
    const rootFill = readColor(rootStyle.backgroundColor);
    const rootBackground = rootFill?.[3] === 1 && rootStyle.backgroundImage === 'none'
      ? luminance(rootFill) : null;
    const rootPaint = {
      hidden: false,
      background: rootBackground,
      // The default frame background is light before inversion. Only use a
      // root-level canvas when a sender stylesheet explicitly makes it dark.
      canvas: rootBackground !== null && rootBackground <= darkLimit ? rootBackground : null,
    };

    function appearance(element) {
      if (!element || element === root) return rootPaint;
      if (styles.has(element)) return styles.get(element);

      const parent = appearance(element.parentElement);
      const style = getStyle(element);
      const color = readColor(style.color);
      const fill = readColor(style.backgroundColor);
      const solidFill = fill?.[3] === 1 && style.backgroundImage === 'none';
      const background = solidFill ? luminance(fill)
        : fill?.[3] === 0 && style.backgroundImage === 'none' ? parent.background : null;
      // The outermost wide surface counts, so a dark callout inside a white
      // newsletter cannot classify the whole message as dark.
      const canvas = parent.canvas ?? (
        solidFill && element.offsetWidth >= minCanvasWidth ? background : null
      );
      const result = {
        background,
        canvas,
        foreground: color?.[3] === 1 ? luminance(color) : null,
        hidden: parent.hidden || style.display === 'none' || Number(style.opacity) === 0,
        visibility: style.visibility,
      };
      styles.set(element, result);
      return result;
    }

    const walker = createTreeWalker(body, NodeFilter.SHOW_TEXT);
    let total = 0;
    let readable = 0;
    let visited = 0;
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      if (++visited > nodeLimit) return false;
      const weight = node.textContent.trim().length;
      const parent = node.parentElement;
      if (!weight || !parent || parent.tagName === 'STYLE') continue;
      const paint = appearance(parent);
      if (paint.hidden || paint.visibility !== 'visible') continue;
      total += weight;
      if (paint.canvas !== null && paint.canvas <= darkLimit &&
          paint.background !== null && paint.background <= darkLimit &&
          paint.foreground !== null &&
          (paint.foreground + 0.05) / (paint.background + 0.05) >= 3) {
        readable += weight;
      }
    }
    return total > 0 && readable >= total * 0.85;
  }

  let measuredWidth = 0;
  function update() {
    const width = root.clientWidth;
    if (!width || width === measuredWidth) return;
    measuredWidth = width;
    root.classList.remove(originalDarkClass);
    // A complex or ambiguous document keeps the normal dark rendering.
    let keepOriginal = false;
    try {
      const body = getBody?.call(document);
      keepOriginal = !!body && isOriginallyDark(body, width * 0.8);
    } catch {
      // Layout inspection is optional for reading the document.
    }
    root.classList.toggle(originalDarkClass, keepOriginal);
  }

  document.addEventListener('DOMContentLoaded', () => {
    update();
    listenForResize(update);
  }, { once: true });
})();
