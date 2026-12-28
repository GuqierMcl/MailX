import type { DOMImperativeFactory } from "expo/dom";

export type DomArg = Parameters<DOMImperativeFactory[string]>[0];

export interface ActiveEditorFormats {
  bold: boolean;
  italic: boolean;
  underline: boolean;
  strike: boolean;
  headingLevel: 0 | 1 | 2 | 3;
  bulletList: boolean;
  orderedList: boolean;
  blockquote: boolean;
  link: boolean;
  linkHref: string | null;
}

export const EMPTY_EDITOR_FORMATS: ActiveEditorFormats = {
  bold: false,
  italic: false,
  underline: false,
  strike: false,
  headingLevel: 0,
  bulletList: false,
  orderedList: false,
  blockquote: false,
  link: false,
  linkHref: null,
};

export interface MailBodyEditorPalette {
  surface: string;
  surfaceMuted: string;
  text: string;
  textMuted: string;
  textSubtle: string;
  primary: string;
  border: string;
}

export interface MailBodyEditorHandle extends DOMImperativeFactory {
  toggleBold: () => void;
  toggleItalic: () => void;
  toggleUnderline: () => void;
  toggleStrike: () => void;
  setHeading: (level: DomArg) => void;
  toggleBulletList: () => void;
  toggleOrderedList: () => void;
  toggleBlockquote: () => void;
  setLink: (url: DomArg) => void;
  unsetLink: () => void;
  clearFormatting: () => void;
  replaceHtml: (html: DomArg) => void;
  upsertCidPreviews: (previewsJson: DomArg) => void;
  insertInlineImages: (imagesJson: DomArg) => void;
  focusEditor: () => void;
  blurEditor: () => void;
}
