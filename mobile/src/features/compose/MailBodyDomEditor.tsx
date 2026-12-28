"use dom";

import React, { forwardRef, useEffect, useMemo, useRef } from "react";
import { useDOMImperativeHandle, type DOMProps } from "expo/dom";
import { Extension, mergeAttributes, Node } from "@tiptap/core";
import HardBreak from "@tiptap/extension-hard-break";
import Link from "@tiptap/extension-link";
import type { Node as ProseMirrorNode } from "@tiptap/pm/model";
import { Plugin, PluginKey } from "@tiptap/pm/state";
import { Decoration, DecorationSet } from "@tiptap/pm/view";
import { EditorContent, useEditor } from "@tiptap/react";
import StarterKit from "@tiptap/starter-kit";

import type {
  ActiveEditorFormats,
  DomArg,
  MailBodyEditorHandle,
  MailBodyEditorPalette,
} from "./editor-types";

export interface MailBodyDomEditorProps {
  dom?: DOMProps;
  initialHtml: string;
  draftKind: "new" | "reply" | "replyAll" | "forward";
  placeholder: string;
  expandQuoteLabel: string;
  isDark: boolean;
  palette: MailBodyEditorPalette;
  onBodyChange: (html: string) => void;
  onFormatStateChange: (state: ActiveEditorFormats) => void;
  onFocusChange?: (focused: boolean) => void;
  onContentHeightChange?: (height: number) => void;
  onEditorReady?: () => void;
}

function allowedMailLink(value: string): boolean {
  const trimmed = value.trim();
  if (
    !/^(https?:\/\/|mailto:)/i.test(trimmed) ||
    Array.from(trimmed).some(
      (character) =>
        character.charCodeAt(0) <= 32 || character.charCodeAt(0) === 127,
    )
  ) {
    return false;
  }
  try {
    const url = new URL(trimmed);
    return url.protocol === "mailto:"
      ? url.pathname.length > 0
      : url.hostname.length > 0;
  } catch {
    return false;
  }
}

function filterClipboardHtml(html: string): string {
  const template = document.createElement("template");
  template.innerHTML = html;
  template.content
    .querySelectorAll(
      "script,style,iframe,object,embed,svg,math,template,noscript,img,video,audio,source,link,meta",
    )
    .forEach((element) => element.remove());

  for (const element of template.content.querySelectorAll("*")) {
    const href = element.tagName === "A" ? element.getAttribute("href") : null;
    const start =
      element.tagName === "OL" ? element.getAttribute("start") : null;
    for (const attr of Array.from(element.attributes)) {
      element.removeAttribute(attr.name);
    }
    if (href && allowedMailLink(href.trim())) {
      element.setAttribute("href", href.trim());
    }
    if (
      start &&
      /^-?\d+$/.test(start) &&
      Number.isSafeInteger(Number(start))
    ) {
      element.setAttribute("start", String(Number(start)));
    }
  }
  return template.innerHTML;
}

function sanitizeSourceSignaturePreview(rawHtml: string): string {
  const template = document.createElement("template");
  template.innerHTML = rawHtml;
  template.content
    .querySelectorAll(
      "script,iframe,object,embed,form,meta,link,base,svg,math,style,template,noscript,audio,video,source",
    )
    .forEach((el) => el.remove());

  // Replace images in source-signature preview so the DOM WebView never performs
  // direct network requests bypassing MailX's proxy or remote-image privacy policy.
  template.content.querySelectorAll("img").forEach((img) => {
    const span = document.createElement("span");
    span.className = "mailx-cid-chip";
    const alt = img.getAttribute("alt")?.trim();
    span.textContent = alt ? `[🖼 ${alt}]` : "[🖼]";
    img.replaceWith(span);
  });

  for (const el of template.content.querySelectorAll("*")) {
    for (const attr of Array.from(el.attributes)) {
      const name = attr.name.toLowerCase();
      if (
        name.startsWith("on") ||
        name === "srcdoc" ||
        name === "formaction" ||
        name === "xlink:href" ||
        name === "href" ||
        name === "src" ||
        name === "style"
      ) {
        el.removeAttribute(attr.name);
      }
    }
  }
  return template.innerHTML;
}

const MailHardBreak = HardBreak.extend({
  addKeyboardShortcuts() {
    return { "Shift-Enter": () => this.editor.commands.setHardBreak() };
  },
});

const MailLink = Link.extend({
  addAttributes() {
    return { href: { default: null } };
  },
}).configure({
  openOnClick: false,
  autolink: true,
  linkOnPaste: true,
  defaultProtocol: "https",
  HTMLAttributes: { target: null, rel: null, class: null },
  isAllowedUri: allowedMailLink,
  shouldAutoLink: allowedMailLink,
});

/**
 * Preserves desktop HTML-source signatures (`data-mailx-signature-mode="source"`)
 * verbatim across mobile round-trips without flattening tables or inline styles.
 */
const SourceSignatureAtom = Node.create({
  name: "sourceSignatureBlock",
  group: "block",
  atom: true,
  selectable: true,
  defining: true,
  addAttributes() {
    return {
      signatureId: {
        default: "",
        parseHTML: (element) =>
          element.getAttribute("data-mailx-signature") ?? "",
      },
      html: {
        default: "",
        parseHTML: (element) => element.innerHTML,
      },
    };
  },
  parseHTML() {
    return [
      {
        tag: 'div[data-mailx-signature][data-mailx-signature-mode="source"]',
      },
    ];
  },
  renderHTML({ node }) {
    const dom = document.createElement("div");
    dom.setAttribute("data-mailx-signature", String(node.attrs.signatureId ?? ""));
    dom.setAttribute("data-mailx-signature-mode", "source");
    dom.innerHTML = String(node.attrs.html ?? "");
    return dom;
  },
  addNodeView() {
    return ({ node }) => {
      const dom = document.createElement("div");
      dom.className = "mailx-source-signature";
      dom.contentEditable = "false";
      dom.innerHTML = sanitizeSourceSignaturePreview(String(node.attrs.html ?? ""));
      // Prevent any link inside a non-editable source signature from navigating the WebView.
      dom.addEventListener("click", (e) => {
        const target = e.target as HTMLElement | null;
        if (target?.closest("a")) {
          e.preventDefault();
          e.stopPropagation();
        }
      });
      return {
        dom,
        ignoreMutation: () => true,
      };
    };
  },
});

/** Visual signature block (`<div data-mailx-signature="...">`). */
const SignatureBlock = Node.create({
  name: "signatureBlock",
  group: "block",
  content: "block+",
  defining: true,
  isolating: false,
  addAttributes() {
    return {
      signatureId: {
        default: "",
        parseHTML: (element) =>
          element.getAttribute("data-mailx-signature") ?? "",
        renderHTML: (attributes) => ({
          "data-mailx-signature": String(attributes.signatureId ?? ""),
        }),
      },
    };
  },
  parseHTML() {
    return [
      {
        tag: "div[data-mailx-signature]",
        getAttrs: (element) =>
          element.getAttribute("data-mailx-signature-mode") === "source"
            ? false
            : null,
      },
    ];
  },
  renderHTML({ HTMLAttributes }) {
    return ["div", mergeAttributes(HTMLAttributes), 0];
  },
});

/**
 * Preserves and previews inline `cid:` images in drafts/signatures on mobile.
 * `renderHTML` strictly emits `<img src="cid:...">` — never `data:` URIs.
 */
function createCidImageExtension(
  cidPreviewMapRef: React.MutableRefObject<Map<string, string>>,
  cidListenersRef: React.MutableRefObject<Set<() => void>>,
  onImageLoadedRef: React.MutableRefObject<() => void>,
) {
  return Node.create({
    name: "cidImage",
    group: "inline",
    inline: true,
    atom: true,
    selectable: true,
    addAttributes() {
      return {
        src: {
          default: "",
          parseHTML: (el) => el.getAttribute("src") ?? "",
        },
        alt: {
          default: null,
          parseHTML: (el) => el.getAttribute("alt"),
        },
        width: {
          default: null,
          parseHTML: (el) => el.getAttribute("width"),
        },
      };
    },
    parseHTML() {
      return [{ tag: 'img[src^="cid:"]' }];
    },
    renderHTML({ HTMLAttributes }) {
      const attrs: Record<string, string> = {};
      if (HTMLAttributes.src) attrs.src = String(HTMLAttributes.src);
      if (HTMLAttributes.alt) attrs.alt = String(HTMLAttributes.alt);
      if (HTMLAttributes.width) attrs.width = String(HTMLAttributes.width);
      return ["img", attrs];
    },
    addNodeView() {
      return ({ node, editor, getPos }) => {
        const wrapper = document.createElement("span");
        wrapper.className = "mailx-cid-node";
        wrapper.contentEditable = "false";

        let currentNode = node;
        let failedDataUri: string | null = null;

        const renderContent = () => {
          const rawSrc = String(currentNode.attrs.src ?? "").trim();
          const cid = rawSrc.replace(/^cid:/i, "").trim();
          const alt = String(currentNode.attrs.alt ?? "").trim();
          const dataUri = cid ? cidPreviewMapRef.current.get(cid) : undefined;

          wrapper.innerHTML = "";
          if (
            dataUri &&
            dataUri.startsWith("data:image/") &&
            dataUri !== failedDataUri
          ) {
            const img = document.createElement("img");
            img.className = "mailx-cid-img";
            img.src = dataUri;
            img.alt = alt;
            const parsedWidth = Number(currentNode.attrs.width);
            if (Number.isFinite(parsedWidth) && parsedWidth > 0) {
              img.style.width = `${Math.round(parsedWidth)}px`;
            }
            img.onload = () => {
              onImageLoadedRef.current();
            };
            img.onerror = () => {
              failedDataUri = dataUri;
              renderContent();
            };
            wrapper.appendChild(img);

            const removeBtn = document.createElement("button");
            removeBtn.type = "button";
            removeBtn.className = "mailx-cid-remove";
            removeBtn.setAttribute("aria-label", "Remove image");
            removeBtn.textContent = "×";
            removeBtn.addEventListener("mousedown", (event) => {
              event.preventDefault();
              event.stopPropagation();
            });
            removeBtn.addEventListener("click", (event) => {
              event.preventDefault();
              event.stopPropagation();
              if (typeof getPos === "function") {
                const pos = getPos();
                if (typeof pos === "number") {
                  editor.view.dispatch(
                    editor.state.tr.delete(pos, pos + currentNode.nodeSize),
                  );
                }
              }
            });
            wrapper.appendChild(removeBtn);
          } else {
            const chip = document.createElement("span");
            chip.className = "mailx-cid-chip";
            chip.textContent = alt ? `[🖼 ${alt}]` : "[🖼 Image]";
            wrapper.appendChild(chip);
          }
        };

        renderContent();
        const listener = () => renderContent();
        cidListenersRef.current.add(listener);

        return {
          dom: wrapper,
          update(updatedNode) {
            if (updatedNode.type !== currentNode.type) {
              return false;
            }
            currentNode = updatedNode;
            renderContent();
            return true;
          },
          destroy() {
            cidListenersRef.current.delete(listener);
          },
          ignoreMutation: () => true,
        };
      };
    },
  });
}

interface FoldRange {
  from: number;
  to: number;
  startIndex: number;
}

const quoteFoldKey = new PluginKey<FoldRange | null>("mailxQuoteFold");

function computeTrailingReplyQuoteRange(doc: ProseMirrorNode): FoldRange | null {
  const count = doc.childCount;
  if (count === 0) return null;

  // Walk backwards past trailing empty paragraphs
  let last = count - 1;
  while (
    last >= 0 &&
    doc.child(last).type.name === "paragraph" &&
    doc.child(last).textContent.trim() === ""
  ) {
    last -= 1;
  }
  if (last < 0 || doc.child(last).type.name !== "blockquote") {
    return null;
  }

  let start = last;
  // Include immediately preceding attribution paragraph (e.g., "On ..., Alice wrote:")
  if (start > 0) {
    const prev = doc.child(start - 1);
    if (
      prev.type.name === "paragraph" &&
      prev.textContent.trim().length > 0 &&
      prev.textContent.trim().length < 240
    ) {
      start -= 1;
    }
  }

  let pos = 0;
  let from = 0;
  let to = 0;
  for (let i = 0; i <= last; i += 1) {
    const size = doc.child(i).nodeSize;
    if (i === start) from = pos;
    pos += size;
    if (i === last) to = pos;
  }
  return to > from ? { from, to, startIndex: start } : null;
}

function createReplyQuoteFoldExtension(
  shouldFoldInitially: boolean,
  expandLabelRef: React.MutableRefObject<string>,
) {
  return Extension.create({
    name: "mailxReplyQuoteFold",
    addProseMirrorPlugins() {
      return [
        new Plugin<FoldRange | null>({
          key: quoteFoldKey,
          state: {
            init: (_config, state) =>
              shouldFoldInitially
                ? computeTrailingReplyQuoteRange(state.doc)
                : null,
            apply: (tr, prev, _oldState, newState) => {
              const meta = tr.getMeta(quoteFoldKey) as
                | { unfold?: boolean; reset?: boolean }
                | undefined;
              if (meta?.unfold) return null;
              if (meta?.reset) {
                return shouldFoldInitially
                  ? computeTrailingReplyQuoteRange(newState.doc)
                  : null;
              }
              if (!prev) return null;

              const mappedFrom = tr.mapping.map(prev.from, 1);
              const mappedTo = tr.mapping.map(prev.to, -1);
              if (mappedTo <= mappedFrom) return null;

              // Permanently unfold if the selection moves into the hidden range
              const { from: selFrom, to: selTo } = newState.selection;
              if (selFrom >= mappedFrom && selFrom < mappedTo) return null;
              if (selTo > mappedFrom && selTo <= mappedTo) return null;

              if (tr.docChanged) {
                const current = computeTrailingReplyQuoteRange(newState.doc);
                if (!current || current.from !== mappedFrom || current.to !== mappedTo) {
                  return null;
                }
                return current;
              }

              return { ...prev, from: mappedFrom, to: mappedTo };
            },
          },
          props: {
            decorations(state) {
              const fold = quoteFoldKey.getState(state);
              if (!fold) {
                return DecorationSet.empty;
              }
              const decorations: Decoration[] = [];
              let pos = 0;
              for (let i = 0; i < state.doc.childCount; i += 1) {
                const child = state.doc.child(i);
                const from = pos;
                const to = pos + child.nodeSize;
                if (from === fold.from) {
                  decorations.push(
                    Decoration.widget(
                      from,
                      (view) => {
                        const btn = document.createElement("button");
                        btn.type = "button";
                        btn.className = "mailx-quote-pill";
                        btn.textContent = "···";
                        btn.title = expandLabelRef.current;
                        btn.setAttribute("aria-label", expandLabelRef.current);
                        btn.addEventListener("mousedown", (e) => {
                          e.preventDefault();
                        });
                        btn.addEventListener("click", (e) => {
                          e.preventDefault();
                          e.stopPropagation();
                          view.dispatch(
                            view.state.tr.setMeta(quoteFoldKey, {
                              unfold: true,
                            }),
                          );
                        });
                        return btn;
                      },
                      {
                        side: -1,
                        key: "mailx-quote-fold",
                        ignoreSelection: true,
                        stopEvent: () => true,
                      },
                    ),
                  );
                }
                if (from >= fold.from && to <= fold.to) {
                  decorations.push(
                    Decoration.node(from, to, {
                      class: "mailx-quote-hidden",
                    }),
                  );
                }
                pos = to;
              }
              return DecorationSet.create(state.doc, decorations);
            },
          },
        }),
      ];
    },
  });
}

const MailBodyDomEditor = forwardRef<MailBodyEditorHandle, MailBodyDomEditorProps>(
  function MailBodyDomEditor(
    {
      initialHtml,
      draftKind,
      placeholder,
      expandQuoteLabel,
      isDark,
      palette,
      onBodyChange,
      onFormatStateChange,
      onFocusChange,
      onContentHeightChange,
      onEditorReady,
    },
    ref,
  ) {
    const suppressEmitRef = useRef(false);
    const wrapRef = useRef<HTMLDivElement | null>(null);
    const lastReportedHeightRef = useRef(0);
    const shouldFoldQuotes = draftKind === "reply" || draftKind === "replyAll";
    const expandLabelRef = useRef(expandQuoteLabel);
    expandLabelRef.current = expandQuoteLabel;
    const onBodyChangeRef = useRef(onBodyChange);
    onBodyChangeRef.current = onBodyChange;
    const onFormatStateChangeRef = useRef(onFormatStateChange);
    onFormatStateChangeRef.current = onFormatStateChange;
    const onFocusChangeRef = useRef(onFocusChange);
    onFocusChangeRef.current = onFocusChange;
    const onContentHeightChangeRef = useRef(onContentHeightChange);
    onContentHeightChangeRef.current = onContentHeightChange;
    const onEditorReadyRef = useRef(onEditorReady);
    onEditorReadyRef.current = onEditorReady;

    const cidPreviewMapRef = useRef<Map<string, string>>(new Map());
    const cidListenersRef = useRef<Set<() => void>>(new Set());
    const reportHeightRef = useRef<() => void>(() => undefined);

    const extensions = useMemo(
      () => [
        StarterKit.configure({
          heading: { levels: [1, 2, 3] },
          code: {},
          codeBlock: false,
          horizontalRule: {},
          hardBreak: false,
          link: false,
          dropcursor: false,
          gapcursor: false,
          trailingNode: false,
        }),
        MailHardBreak,
        MailLink,
        SourceSignatureAtom,
        SignatureBlock,
        createCidImageExtension(
          cidPreviewMapRef,
          cidListenersRef,
          reportHeightRef,
        ),
        createReplyQuoteFoldExtension(shouldFoldQuotes, expandLabelRef),
      ],
      [shouldFoldQuotes],
    );

    const emitFormatState = (ed: ReturnType<typeof useEditor>) => {
      if (!ed) return;
      const headingLevel: 0 | 1 | 2 | 3 = ed.isActive("heading", { level: 1 })
        ? 1
        : ed.isActive("heading", { level: 2 })
          ? 2
          : ed.isActive("heading", { level: 3 })
            ? 3
            : 0;
      const linkAttrs = ed.getAttributes("link") as { href?: string | null };
      onFormatStateChangeRef.current({
        bold: ed.isActive("bold"),
        italic: ed.isActive("italic"),
        underline: ed.isActive("underline"),
        strike: ed.isActive("strike"),
        headingLevel,
        bulletList: ed.isActive("bulletList"),
        orderedList: ed.isActive("orderedList"),
        blockquote: ed.isActive("blockquote"),
        link: ed.isActive("link"),
        linkHref: typeof linkAttrs.href === "string" ? linkAttrs.href : null,
      });
    };

    const editor = useEditor(
      {
        extensions,
        content: initialHtml || "<p></p>",
        injectCSS: false,
        parseOptions: { preserveWhitespace: "full" },
        editorProps: {
          attributes: {
            class: "mailx-editor-content",
            "data-placeholder": placeholder,
            role: "textbox",
            "aria-multiline": "true",
          },
          transformPastedHTML: filterClipboardHtml,
        },
        onUpdate({ editor: ed }) {
          if (!suppressEmitRef.current) {
            onBodyChangeRef.current(ed.getHTML());
          }
          emitFormatState(ed);
        },
        onSelectionUpdate({ editor: ed }) {
          emitFormatState(ed);
        },
        onFocus() {
          onFocusChangeRef.current?.(true);
        },
        onBlur() {
          onFocusChangeRef.current?.(false);
        },
      },
      [extensions],
    );

    useEffect(() => {
      if (!editor) return;
      emitFormatState(editor);
      let cancelled = false;
      const frame = requestAnimationFrame(() => {
        if (!cancelled) {
          onEditorReadyRef.current?.();
        }
      });
      return () => {
        cancelled = true;
        cancelAnimationFrame(frame);
      };
      // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [editor]);

    useEffect(() => {
      const el = wrapRef.current;
      if (!el) return;

      const reportHeight = () => {
        const nextHeight = Math.ceil(
          Math.max(el.offsetHeight, el.scrollHeight, 280),
        );
        if (Math.abs(nextHeight - lastReportedHeightRef.current) >= 2) {
          lastReportedHeightRef.current = nextHeight;
          onContentHeightChangeRef.current?.(nextHeight);
        }
      };

      reportHeightRef.current = reportHeight;
      reportHeight();

      if (typeof ResizeObserver === "undefined") {
        return;
      }

      const observer = new ResizeObserver(() => {
        reportHeight();
      });
      observer.observe(el);
      return () => observer.disconnect();
    }, [editor]);

    useDOMImperativeHandle(
      ref,
      () => ({
        toggleBold: () => {
          editor?.chain().focus().toggleBold().run();
        },
        toggleItalic: () => {
          editor?.chain().focus().toggleItalic().run();
        },
        toggleUnderline: () => {
          editor?.chain().focus().toggleUnderline().run();
        },
        toggleStrike: () => {
          editor?.chain().focus().toggleStrike().run();
        },
        setHeading: (level: DomArg) => {
          if (!editor) return;
          if (level === 1 || level === 2 || level === 3) {
            editor.chain().focus().toggleHeading({ level }).run();
          } else {
            editor.chain().focus().setParagraph().run();
          }
        },
        toggleBulletList: () => {
          editor?.chain().focus().toggleBulletList().run();
        },
        toggleOrderedList: () => {
          editor?.chain().focus().toggleOrderedList().run();
        },
        toggleBlockquote: () => {
          editor?.chain().focus().toggleBlockquote().run();
        },
        setLink: (url: DomArg) => {
          if (!editor || typeof url !== "string") return;
          const trimmed = url.trim();
          if (!allowedMailLink(trimmed)) return;
          const { empty } = editor.state.selection;
          if (empty) {
            editor
              .chain()
              .focus()
              .insertContent({
                type: "text",
                text: trimmed,
                marks: [{ type: "link", attrs: { href: trimmed } }],
              })
              .run();
          } else {
            editor
              .chain()
              .focus()
              .extendMarkRange("link")
              .setLink({ href: trimmed })
              .run();
          }
        },
        unsetLink: () => {
          editor?.chain().focus().extendMarkRange("link").unsetLink().run();
        },
        clearFormatting: () => {
          editor?.chain().focus().unsetAllMarks().clearNodes().run();
        },
        replaceHtml: (html: DomArg) => {
          if (!editor || typeof html !== "string") return;
          suppressEmitRef.current = true;
          try {
            editor.commands.setContent(html || "<p></p>", {
              emitUpdate: false,
            });
            editor.view.dispatch(
              editor.state.tr.setMeta(quoteFoldKey, { reset: true }),
            );
          } finally {
            suppressEmitRef.current = false;
          }
          emitFormatState(editor);
        },
        upsertCidPreviews: (previewsJson: DomArg) => {
          let parsed: unknown = previewsJson;
          if (typeof previewsJson === "string") {
            try {
              parsed = JSON.parse(previewsJson);
            } catch {
              return;
            }
          }
          if (!parsed || typeof parsed !== "object") return;
          let changed = false;
          for (const [cid, uri] of Object.entries(
            parsed as Record<string, unknown>,
          )) {
            if (
              typeof cid === "string" &&
              cid.trim().length > 0 &&
              typeof uri === "string" &&
              uri.startsWith("data:image/")
            ) {
              if (cidPreviewMapRef.current.get(cid) !== uri) {
                cidPreviewMapRef.current.set(cid, uri);
                changed = true;
              }
            }
          }
          if (changed) {
            cidListenersRef.current.forEach((fn) => fn());
            requestAnimationFrame(() => reportHeightRef.current());
          }
        },
        insertInlineImages: (imagesJson: DomArg) => {
          if (!editor) return;
          let parsed: unknown = imagesJson;
          if (typeof imagesJson === "string") {
            try {
              parsed = JSON.parse(imagesJson);
            } catch {
              return;
            }
          }
          if (!Array.isArray(parsed) || parsed.length === 0) return;
          const nodes: Array<{
            type: "cidImage";
            attrs: { src: string; alt: string | null };
          }> = [];
          for (const item of parsed) {
            if (
              item &&
              typeof item === "object" &&
              typeof (item as { contentId?: unknown }).contentId === "string"
            ) {
              const contentId = (item as { contentId: string }).contentId.trim();
              if (!contentId) continue;
              const rawName = (item as { fileName?: unknown }).fileName;
              nodes.push({
                type: "cidImage",
                attrs: {
                  src: `cid:${contentId}`,
                  alt:
                    typeof rawName === "string" && rawName.trim()
                      ? rawName.trim()
                      : null,
                },
              });
            }
          }
          if (nodes.length === 0) return;

          // If the editor isn't focused, insert before any signature or folded quote block.
          if (!editor.isFocused) {
            const doc = editor.state.doc;
            const fold = quoteFoldKey.getState(editor.state);
            let targetPos: number | null = null;
            let offset = 0;
            for (let i = 0; i < doc.childCount; i += 1) {
              const child = doc.child(i);
              if (
                child.type.name === "signatureBlock" ||
                child.type.name === "sourceSignatureBlock"
              ) {
                targetPos = Math.max(1, offset);
                break;
              }
              offset += child.nodeSize;
            }
            if (targetPos === null && fold && fold.from > 1) {
              targetPos = Math.max(1, fold.from - 1);
            }
            if (targetPos !== null) {
              editor.commands.focus(targetPos);
            } else {
              editor.commands.focus("end");
            }
          }

          editor.chain().focus().insertContent(nodes).run();
          requestAnimationFrame(() => reportHeightRef.current());
        },
        focusEditor: () => {
          editor?.commands.focus("start");
        },
        blurEditor: () => {
          editor?.commands.blur();
        },
      }),
      [editor],
    );

    const isEmpty = Boolean(editor && editor.isEmpty);

    const css = `
      *, *::before, *::after { box-sizing: border-box; }
      html, body, #root {
        margin: 0;
        padding: 0;
        width: 100%;
        min-width: 100%;
        overflow-x: hidden;
        background: transparent;
        color: ${palette.text};
        font-family: -apple-system, BlinkMacSystemFont, "SF Pro Text", "Roboto", "Helvetica Neue", sans-serif;
        font-size: 16px;
        line-height: 1.55;
        -webkit-text-size-adjust: 100%;
        color-scheme: ${isDark ? "dark" : "light"};
      }
      .mailx-editor-wrap {
        position: relative;
        width: 100%;
        min-height: 280px;
        padding: 14px 16px 40px 16px;
        cursor: text;
      }
      .mailx-placeholder {
        position: absolute;
        top: 14px;
        left: 16px;
        right: 16px;
        color: ${palette.textSubtle};
        font-size: 16px;
        line-height: 1.55;
        white-space: pre-wrap;
        word-break: normal;
        overflow-wrap: break-word;
        pointer-events: none;
        user-select: none;
      }
      .mailx-editor-content {
        outline: none;
        min-height: 200px;
        word-break: break-word;
        white-space: pre-wrap;
      }
      .mailx-editor-content p {
        margin: 0 0 8px 0;
      }
      .mailx-editor-content h1 {
        font-size: 22px;
        font-weight: 700;
        margin: 12px 0 8px 0;
        line-height: 1.3;
      }
      .mailx-editor-content h2 {
        font-size: 19px;
        font-weight: 700;
        margin: 10px 0 6px 0;
        line-height: 1.35;
      }
      .mailx-editor-content h3 {
        font-size: 17px;
        font-weight: 600;
        margin: 8px 0 6px 0;
        line-height: 1.4;
      }
      .mailx-editor-content ul, .mailx-editor-content ol {
        margin: 4px 0 10px 0;
        padding-left: 22px;
      }
      .mailx-editor-content li {
        margin-bottom: 3px;
      }
      .mailx-editor-content blockquote {
        margin: 8px 0;
        padding-left: 12px;
        border-left: 3px solid ${palette.border};
        color: ${palette.textMuted};
      }
      .mailx-editor-content a {
        color: ${palette.primary};
        text-decoration: underline;
      }
      .mailx-editor-content code {
        background: ${palette.surfaceMuted};
        padding: 1px 4px;
        border-radius: 4px;
        font-family: ui-monospace, SFMono-Regular, Menlo, monospace;
        font-size: 14px;
      }
      .mailx-editor-content hr {
        border: none;
        border-top: 1px solid ${palette.border};
        margin: 12px 0;
      }
      .mailx-editor-content div[data-mailx-signature],
      .mailx-source-signature {
        margin-top: 14px;
        padding-top: 10px;
        border-top: 1px dashed ${palette.border};
        color: ${palette.textMuted};
        font-size: 14px;
      }
      .mailx-cid-node {
        position: relative;
        display: inline-block;
        max-width: 100%;
        vertical-align: middle;
        margin: 4px 2px;
      }
      .mailx-cid-img {
        display: block;
        max-width: 100%;
        height: auto;
        max-height: 320px;
        border-radius: 10px;
        border: 1px solid ${palette.border};
      }
      .ProseMirror-selectednode .mailx-cid-img {
        outline: 2px solid ${palette.primary};
        outline-offset: 2px;
      }
      .mailx-cid-remove {
        position: absolute;
        top: 6px;
        right: 6px;
        width: 24px;
        height: 24px;
        border-radius: 12px;
        border: 1px solid ${palette.border};
        background: ${palette.surface};
        color: ${palette.text};
        font-size: 16px;
        line-height: 20px;
        text-align: center;
        padding: 0;
        cursor: pointer;
        opacity: 0.92;
      }
      .mailx-cid-chip {
        display: inline-block;
        padding: 2px 6px;
        margin: 0 2px;
        border-radius: 6px;
        background: ${palette.surfaceMuted};
        color: ${palette.textMuted};
        font-size: 13px;
      }
      .mailx-quote-hidden {
        display: none !important;
      }
      .mailx-quote-pill {
        display: inline-flex;
        align-items: center;
        justify-content: center;
        margin: 8px 0;
        padding: 2px 10px;
        border-radius: 999px;
        border: 1px solid ${palette.border};
        background: ${palette.surfaceMuted};
        color: ${palette.textMuted};
        font-size: 14px;
        font-weight: 700;
        letter-spacing: 2px;
        cursor: pointer;
      }
    `;

    return (
      <div
        ref={wrapRef}
        className="mailx-editor-wrap"
        onClick={(e) => {
          if (e.target === e.currentTarget && editor) {
            const fold = quoteFoldKey.getState(editor.state);
            if (fold && fold.from > 1) {
              editor.commands.focus(Math.max(1, fold.from - 1));
            } else {
              editor.commands.focus("end");
            }
          }
        }}
      >
        <style>{css}</style>
        {isEmpty ? <div className="mailx-placeholder">{placeholder}</div> : null}
        <EditorContent editor={editor} />
      </div>
    );
  },
);

export default MailBodyDomEditor;
