import React from "react";
import { Text, type StyleProp, type TextProps, type TextStyle } from "react-native";

import type { PreviewLines, SnippetSegment } from "@mailx/generated/accounts";

import {
  highlightSegments,
  trimLeadingToFirstHit,
  type HighlightTerm,
} from "@/lib/search-highlight";
import { useMailxTheme } from "@/theme/theme-context";

export interface HighlightedTextProps extends Omit<TextProps, "children"> {
  text: string;
  terms?: readonly HighlightTerm[];
  previewLines?: Exclude<PreviewLines, "none">;
  style?: StyleProp<TextStyle>;
}

export function HighlightedText({
  text,
  terms,
  previewLines,
  style,
  ...rest
}: HighlightedTextProps) {
  const { palette } = useMailxTheme();
  const raw = terms && terms.length > 0 ? highlightSegments(text, terms) : null;
  if (!raw) {
    return (
      <Text style={style} {...rest}>
        {text}
      </Text>
    );
  }
  const segments = previewLines
    ? trimLeadingToFirstHit(raw, previewLines)
    : raw;
  const hitStyle: TextStyle = {
    backgroundColor: palette.isDark
      ? "rgba(251, 191, 36, 0.28)"
      : "rgba(252, 211, 77, 0.45)",
    color: palette.text,
  };
  return (
    <Text style={style} {...rest}>
      {segments.map((seg, idx) =>
        seg.hit ? (
          <Text key={idx} style={hitStyle}>
            {seg.text}
          </Text>
        ) : (
          <React.Fragment key={idx}>{seg.text}</React.Fragment>
        ),
      )}
    </Text>
  );
}

export interface HighlightedSnippetProps extends Omit<TextProps, "children"> {
  segments: readonly SnippetSegment[];
  previewLines?: Exclude<PreviewLines, "none">;
  style?: StyleProp<TextStyle>;
}

export function HighlightedSnippet({
  segments,
  previewLines,
  style,
  ...rest
}: HighlightedSnippetProps) {
  const { palette } = useMailxTheme();
  const display = previewLines
    ? trimLeadingToFirstHit([...segments], previewLines)
    : segments;
  const hitStyle: TextStyle = {
    backgroundColor: palette.isDark
      ? "rgba(251, 191, 36, 0.28)"
      : "rgba(252, 211, 77, 0.45)",
    color: palette.text,
  };
  return (
    <Text style={style} {...rest}>
      {display.map((seg, idx) =>
        seg.hit ? (
          <Text key={idx} style={hitStyle}>
            {seg.text}
          </Text>
        ) : (
          <React.Fragment key={idx}>{seg.text}</React.Fragment>
        ),
      )}
    </Text>
  );
}
