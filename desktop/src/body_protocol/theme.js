// Keep a sender's dark palette when the reading canvas and most visible sender
// text already have dark backgrounds with readable foregrounds. Classify
// computed styles so inline CSS, stylesheet rules, inheritance and legacy table
// bgcolor all count, while caching native prototype accessors up front to
// resist DOM clobbering and ignoring collapsed <details> bodies and host UI.
(() => {
  const doc = document;
  const win = window;
  const docElDesc = Object.getOwnPropertyDescriptor(Document.prototype, 'documentElement');
  const bodyDesc = Object.getOwnPropertyDescriptor(Document.prototype, 'body')
    ?? (typeof HTMLDocument !== 'undefined'
      ? Object.getOwnPropertyDescriptor(HTMLDocument.prototype, 'body')
      : undefined);
  const readyStateDesc = Object.getOwnPropertyDescriptor(Document.prototype, 'readyState');
  const parentElDesc = Object.getOwnPropertyDescriptor(Node.prototype, 'parentElement');
  const firstChildDesc = Object.getOwnPropertyDescriptor(Node.prototype, 'firstChild');
  const nextSiblingDesc = Object.getOwnPropertyDescriptor(Node.prototype, 'nextSibling');
  const nodeTypeDesc = Object.getOwnPropertyDescriptor(Node.prototype, 'nodeType');
  const textDesc = Object.getOwnPropertyDescriptor(Node.prototype, 'textContent');
  const tagDesc = Object.getOwnPropertyDescriptor(Element.prototype, 'tagName');
  const classListDesc = Object.getOwnPropertyDescriptor(Element.prototype, 'classList');
  const clientWDesc = Object.getOwnPropertyDescriptor(Element.prototype, 'clientWidth');
  const offsetWDesc = typeof HTMLElement !== 'undefined'
    ? Object.getOwnPropertyDescriptor(HTMLElement.prototype, 'offsetWidth')
    : undefined;
  const hasAttr = Element.prototype.hasAttribute;
  const clsAdd = typeof DOMTokenList !== 'undefined' ? DOMTokenList.prototype.add : undefined;
  const clsRm = typeof DOMTokenList !== 'undefined' ? DOMTokenList.prototype.remove : undefined;
  const clsContains = typeof DOMTokenList !== 'undefined' ? DOMTokenList.prototype.contains : undefined;
  const addEvt = EventTarget.prototype.addEventListener;
  const createTreeWalker = Document.prototype.createTreeWalker;
  const nextWalkerNode = typeof TreeWalker !== 'undefined' ? TreeWalker.prototype.nextNode : undefined;
  const showText = typeof NodeFilter !== 'undefined' ? NodeFilter.SHOW_TEXT : 4;
  const getStyle = typeof win.getComputedStyle === 'function' ? win.getComputedStyle.bind(win) : null;
  const HtmlEl = typeof win.HTMLElement === 'function' ? win.HTMLElement : null;
  const WM = typeof WeakMap === 'function' ? WeakMap : null;

  if (
    !docElDesc?.get || !bodyDesc?.get || !parentElDesc?.get || !firstChildDesc?.get
    || !nextSiblingDesc?.get || !nodeTypeDesc?.get || !textDesc?.get || !tagDesc?.get
    || !classListDesc?.get || !clientWDesc?.get || !hasAttr || !clsAdd || !clsRm
    || !clsContains || !addEvt || !createTreeWalker || !getStyle || !WM
  ) {
    return;
  }

  const root = docElDesc.get.call(doc);
  if (!root) return;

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

  function isFirstSummaryOfDetails(detailsEl, candidate) {
    for (let child = firstChildDesc.get.call(detailsEl); child; child = nextSiblingDesc.get.call(child)) {
      if (nodeTypeDesc.get.call(child) === 1 && tagDesc.get.call(child) === 'SUMMARY') {
        return child === candidate;
      }
    }
    return false;
  }

  function elementOffsetWidth(element) {
    if (!offsetWDesc?.get || !HtmlEl || !(element instanceof HtmlEl)) return 0;
    return offsetWDesc.get.call(element);
  }

  function isOriginallyDark(body, minCanvasWidth) {
    const styles = new WM();
    const rootStyle = getStyle(root);
    const rootFill = readColor(rootStyle.backgroundColor);
    const rootBackground = rootFill?.[3] === 1 && rootStyle.backgroundImage === 'none'
      ? luminance(rootFill) : null;
    const rootPaint = {
      hidden: false,
      hostUi: false,
      background: rootBackground,
      // The default frame background is light before inversion. Only use a
      // root-level canvas when a sender stylesheet explicitly makes it dark.
      canvas: rootBackground !== null && rootBackground <= darkLimit ? rootBackground : null,
    };

    function appearance(element) {
      if (!element || element === root) return rootPaint;
      if (styles.has(element)) return styles.get(element);

      const parentEl = parentElDesc.get.call(element);
      const parent = appearance(parentEl);
      const tag = tagDesc.get.call(element);
      const parentTag = parentEl && parentEl !== root ? tagDesc.get.call(parentEl) : '';
      const hiddenByDetails = parentTag === 'DETAILS'
        && !hasAttr.call(parentEl, 'open')
        && (tag !== 'SUMMARY' || !isFirstSummaryOfDetails(parentEl, element));
      const classes = classListDesc.get.call(element);
      const parentClasses = parentEl && parentEl !== root ? classListDesc.get.call(parentEl) : null;
      const isQuoteSummary = tag === 'SUMMARY'
        && parentTag === 'DETAILS'
        && Boolean(parentClasses && clsContains.call(parentClasses, 'mailx-quote'));
      const isBlockedPlaceholder = Boolean(classes && clsContains.call(classes, 'mailx-blocked-image'));
      const hostUi = parent.hostUi || isQuoteSummary || isBlockedPlaceholder;

      if (parent.hidden || hiddenByDetails || hostUi) {
        const skipped = {
          background: null,
          canvas: null,
          foreground: null,
          hidden: parent.hidden || hiddenByDetails,
          hostUi,
          visibility: 'hidden',
        };
        styles.set(element, skipped);
        return skipped;
      }

      const style = getStyle(element);
      const color = readColor(style.color);
      const fill = readColor(style.backgroundColor);
      const solidFill = fill?.[3] === 1 && style.backgroundImage === 'none';
      const background = solidFill ? luminance(fill)
        : fill?.[3] === 0 && style.backgroundImage === 'none' ? parent.background : null;
      // The outermost wide surface counts, so a dark callout inside a white
      // newsletter cannot classify the whole message as dark.
      const canvas = parent.canvas ?? (
        solidFill && elementOffsetWidth(element) >= minCanvasWidth ? background : null
      );
      const result = {
        background,
        canvas,
        foreground: color?.[3] === 1 ? luminance(color) : null,
        hidden: style.display === 'none' || Number(style.opacity) === 0,
        hostUi: false,
        visibility: style.visibility,
      };
      styles.set(element, result);
      return result;
    }

    const walker = createTreeWalker.call(doc, body, showText);
    const step = () => (nextWalkerNode ? nextWalkerNode.call(walker) : walker.nextNode());
    let total = 0;
    let readable = 0;
    let visited = 0;
    for (let node = step(); node; node = step()) {
      if (++visited > nodeLimit) return false;
      const text = textDesc.get.call(node) || '';
      const weight = text.trim().length;
      const parent = parentElDesc.get.call(node);
      if (!weight || !parent) continue;
      const parentTag = tagDesc.get.call(parent).toUpperCase();
      if (parentTag === 'STYLE' || (parentTag === 'DETAILS' && !hasAttr.call(parent, 'open'))) {
        continue;
      }
      const paint = appearance(parent);
      if (paint.hidden || paint.hostUi || paint.visibility !== 'visible') continue;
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
    try {
      const width = clientWDesc.get.call(root);
      if (!width || width === measuredWidth) return;
      measuredWidth = width;
      const rootClasses = classListDesc.get.call(root);
      clsRm.call(rootClasses, originalDarkClass);
      // A complex or ambiguous document keeps the normal dark rendering.
      let keepOriginal = false;
      try {
        const body = bodyDesc.get.call(doc);
        keepOriginal = !!body && isOriginallyDark(body, width * 0.8);
      } catch {
        // Layout inspection is optional for reading the document.
      }
      if (keepOriginal) {
        clsAdd.call(rootClasses, originalDarkClass);
      }
    } catch {
      // Never block reading if the host document is unavailable.
    }
  }

  function start() {
    update();
    addEvt.call(win, 'resize', update);
  }

  try {
    const readyState = readyStateDesc?.get ? readyStateDesc.get.call(doc) : doc.readyState;
    if (readyState === 'loading') {
      addEvt.call(doc, 'DOMContentLoaded', start, { once: true });
    } else {
      start();
    }
  } catch {
    // Reading-first: never block rendering if lifecycle hooks fail.
  }
})();
