import React from "react";
import { StyleSheet, TextInput, View } from "react-native";

import {
  htmlToEditablePlainText,
  plainTextToHtml,
} from "@/lib/compose-helpers";

interface ComposeEditorBoundaryProps {
  getFallbackHtml: () => string;
  placeholder: string;
  textColor: string;
  placeholderColor: string;
  onFallbackChange: (html: string) => void;
  children: React.ReactNode;
}

interface ComposeEditorBoundaryState {
  hasError: boolean;
  plainText: string;
}

/**
 * Isolates the rich-text DOM WebView editor: if WebView mounting fails on any
 * device or OS build, falls back cleanly to a native multiline TextInput so
 * composing and sending mail always remains available.
 */
export class ComposeEditorBoundary extends React.Component<
  ComposeEditorBoundaryProps,
  ComposeEditorBoundaryState
> {
  constructor(props: ComposeEditorBoundaryProps) {
    super(props);
    this.state = {
      hasError: false,
      plainText: "",
    };
  }

  static getDerivedStateFromError(): Partial<ComposeEditorBoundaryState> {
    return { hasError: true };
  }

  componentDidCatch(error: Error): void {
    console.warn("[MailX compose] Falling back to plain-text editor:", error.message);
    this.setState({
      plainText: htmlToEditablePlainText(this.props.getFallbackHtml()),
    });
  }

  render(): React.ReactNode {
    if (this.state.hasError) {
      return (
        <View style={styles.fallbackWrap}>
          <TextInput
            multiline
            value={this.state.plainText}
            onChangeText={(text) => {
              this.setState({ plainText: text });
              this.props.onFallbackChange(plainTextToHtml(text));
            }}
            placeholder={this.props.placeholder}
            placeholderTextColor={this.props.placeholderColor}
            textAlignVertical="top"
            style={[styles.fallbackInput, { color: this.props.textColor }]}
          />
        </View>
      );
    }
    return this.props.children;
  }
}

const styles = StyleSheet.create({
  fallbackWrap: {
    minHeight: 240,
    paddingHorizontal: 16,
    paddingVertical: 12,
  },
  fallbackInput: {
    minHeight: 200,
    fontSize: 16,
    lineHeight: 24,
  },
});
