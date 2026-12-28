import React, {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useRef,
  useState,
} from "react";
import {
  Keyboard,
  Pressable,
  StyleSheet,
  Text,
  TextInput,
  View,
} from "react-native";
import { Ionicons } from "@expo/vector-icons";
import { useTranslation } from "react-i18next";

import type { ContactSuggestion, MailAddress } from "@mailx/generated/accounts";

import {
  dedupeRecipients,
  formatCollapsedRecipients,
  formatRecipientChip,
  isValidEmailAddress,
  parseRecipientInput,
} from "@/lib/compose-helpers";
import { mobileClient } from "@/lib/mobile-client";
import { useMailxTheme } from "@/theme/theme-context";

export interface RecipientFieldHandle {
  /** Commits any uncommitted input text and returns the resulting recipient list. */
  commitPending: () => MailAddress[];
  focus: () => void;
  /** Pre-fills the input with an address string (e.g. when editing an existing chip) and focuses it. */
  editText: (text: string) => void;
}

export interface RecipientFieldProps {
  label: string;
  recipients: MailAddress[];
  onChange: (next: MailAddress[]) => void;
  placeholder?: string;
  rightAccessory?: React.ReactNode;
  collapsible?: boolean;
  onSubmitNext?: () => void;
  /** Lowercased addresses already present in other rows or sender address, excluded from suggestions. */
  excludedAddresses?: ReadonlySet<string>;
  /** Called when the user taps an existing recipient chip body (not its remove button). */
  onPressChip?: (index: number, recipient: MailAddress) => void;
}

export const RecipientField = forwardRef<
  RecipientFieldHandle,
  RecipientFieldProps
>(function RecipientField(
  {
    label,
    recipients,
    onChange,
    placeholder,
    rightAccessory,
    collapsible = false,
    onSubmitNext,
    excludedAddresses,
    onPressChip,
  },
  ref,
) {
  const { palette } = useMailxTheme();
  const { t, i18n } = useTranslation();
  const inputRef = useRef<React.ComponentRef<typeof TextInput>>(null);

  const [inputText, setInputText] = useState("");
  const inputTextRef = useRef("");
  inputTextRef.current = inputText;
  const [focused, setFocused] = useState(false);
  const [suggestions, setSuggestions] = useState<ContactSuggestion[]>([]);
  const [showingFrequent, setShowingFrequent] = useState(false);
  const suggestTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const blurTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const requestSeqRef = useRef(0);

  const clearBlurTimer = useCallback(() => {
    if (blurTimerRef.current) {
      clearTimeout(blurTimerRef.current);
      blurTimerRef.current = null;
    }
  }, []);

  useEffect(() => {
    return () => {
      clearBlurTimer();
    };
  }, [clearBlurTimer]);

  const locale: "zh-CN" | "en" = i18n.language.startsWith("zh") ? "zh-CN" : "en";

  const commitText = useCallback(
    (raw: string): MailAddress[] => {
      const parsed = parseRecipientInput(raw);
      if (parsed.length === 0) {
        setInputText("");
        setSuggestions([]);
        return recipients;
      }
      const merged = dedupeRecipients([...recipients, ...parsed]);
      onChange(merged);
      setInputText("");
      setSuggestions([]);
      return merged;
    },
    [onChange, recipients],
  );

  useImperativeHandle(
    ref,
    () => ({
      commitPending: () => {
        if (!inputText.trim()) return recipients;
        return commitText(inputText);
      },
      focus: () => {
        setFocused(true);
        requestAnimationFrame(() => inputRef.current?.focus());
      },
      editText: (text: string) => {
        clearBlurTimer();
        setInputText(text);
        inputTextRef.current = text;
        setFocused(true);
        requestAnimationFrame(() => inputRef.current?.focus());
      },
    }),
    [clearBlurTimer, commitText, inputText, recipients],
  );

  // Empty-focus frequent contacts + 80ms debounced contact autocomplete
  useEffect(() => {
    if (suggestTimerRef.current) {
      clearTimeout(suggestTimerRef.current);
      suggestTimerRef.current = null;
    }
    if (!focused) {
      setSuggestions([]);
      setShowingFrequent(false);
      return;
    }

    const query = inputText.trim();
    const seq = ++requestSeqRef.current;
    const isExcluded = (address: string) => {
      const lower = address.trim().toLowerCase();
      if (!lower) return true;
      if (excludedAddresses?.has(lower)) return true;
      return recipients.some((r) => r.address.trim().toLowerCase() === lower);
    };

    if (query.length === 0) {
      void mobileClient
        .contactsListCollected({
          limit: 14,
          includeSaved: true,
          sort: "frequency",
        })
        .then((items) => {
          if (seq !== requestSeqRef.current) return;
          const mapped: ContactSuggestion[] = items
            .filter((item) => !isExcluded(item.address))
            .slice(0, 6)
            .map((item) => ({
              name: item.name,
              address: item.address,
            }));
          setShowingFrequent(mapped.length > 0);
          setSuggestions(mapped);
        })
        .catch(() => {
          if (seq === requestSeqRef.current) {
            setSuggestions([]);
            setShowingFrequent(false);
          }
        });
      return;
    }

    suggestTimerRef.current = setTimeout(() => {
      void mobileClient
        .contactsSuggest(query, 8)
        .then((items) => {
          if (seq !== requestSeqRef.current) return;
          setShowingFrequent(false);
          setSuggestions(items.filter((item) => !isExcluded(item.address)));
        })
        .catch(() => {
          if (seq === requestSeqRef.current) {
            setSuggestions([]);
            setShowingFrequent(false);
          }
        });
    }, 80);

    return () => {
      if (suggestTimerRef.current) {
        clearTimeout(suggestTimerRef.current);
      }
    };
  }, [excludedAddresses, focused, inputText, recipients]);

  const handleChangeText = (text: string) => {
    // Commit immediately when user enters separator punctuation
    if (/[,;，；\n]$/.test(text)) {
      commitText(text);
      return;
    }
    setInputText(text);
  };

  const handleRemove = (index: number) => {
    const next = recipients.filter((_, i) => i !== index);
    onChange(next);
  };

  const handlePickSuggestion = (contact: ContactSuggestion) => {
    clearBlurTimer();
    const merged = dedupeRecipients([
      ...recipients,
      { name: contact.name || null, address: contact.address },
    ]);
    onChange(merged);
    setInputText("");
    inputTextRef.current = "";
    setSuggestions([]);
  };

  const showCollapsedSummary =
    collapsible && !focused && recipients.length > 1 && !inputText.trim();

  return (
    <View style={[styles.wrapper, { borderBottomColor: palette.listDivider }]}>
      <Pressable
        style={styles.row}
        onPress={() => {
          setFocused(true);
          requestAnimationFrame(() => inputRef.current?.focus());
        }}
      >
        <Text style={[styles.label, { color: palette.textSubtle }]}>
          {label}
        </Text>

        <View style={styles.fieldBody}>
          {showCollapsedSummary ? (
            <Text
              style={[styles.collapsedText, { color: palette.text }]}
              numberOfLines={1}
            >
              {formatCollapsedRecipients(recipients, locale)}
            </Text>
          ) : (
            <View style={styles.chipsWrap}>
              {recipients.map((recipient, idx) => {
                const valid = isValidEmailAddress(recipient.address);
                return (
                  <View
                    key={`${recipient.address.toLowerCase()}-${idx}`}
                    style={[
                      styles.chip,
                      {
                        backgroundColor: valid
                          ? palette.surfaceMuted
                          : palette.destructiveBg,
                        borderColor: valid
                          ? "transparent"
                          : palette.destructive,
                        borderWidth: valid ? 0 : StyleSheet.hairlineWidth,
                      },
                    ]}
                  >
                    <Pressable
                      disabled={!onPressChip}
                      onPress={() => {
                        clearBlurTimer();
                        Keyboard.dismiss();
                        onPressChip?.(idx, recipient);
                      }}
                      style={({ pressed }) => [
                        styles.chipLabelPress,
                        pressed ? { opacity: 0.7 } : undefined,
                      ]}
                      accessibilityRole="button"
                      accessibilityLabel={recipient.address}
                    >
                      <Text
                        style={[
                          styles.chipText,
                          { color: valid ? palette.text : palette.destructive },
                        ]}
                        numberOfLines={1}
                      >
                        {formatRecipientChip(recipient)}
                      </Text>
                    </Pressable>
                    <Pressable
                      onPress={() => handleRemove(idx)}
                      hitSlop={6}
                      accessibilityRole="button"
                      accessibilityLabel={`Remove ${recipient.address}`}
                    >
                      <Ionicons
                        name="close-circle"
                        size={15}
                        color={valid ? palette.textSubtle : palette.destructive}
                      />
                    </Pressable>
                  </View>
                );
              })}

              <TextInput
                ref={inputRef}
                value={inputText}
                onChangeText={handleChangeText}
                onFocus={() => {
                  clearBlurTimer();
                  setFocused(true);
                }}
                onBlur={() => {
                  clearBlurTimer();
                  // Defer commit & blur so tapping a contact suggestion fires first
                  blurTimerRef.current = setTimeout(() => {
                    blurTimerRef.current = null;
                    if (inputTextRef.current.trim()) {
                      commitText(inputTextRef.current);
                    }
                    setFocused(false);
                    setSuggestions([]);
                  }, 150);
                }}
                onKeyPress={({ nativeEvent }) => {
                  if (
                    nativeEvent.key === "Backspace" &&
                    inputText === "" &&
                    recipients.length > 0
                  ) {
                    handleRemove(recipients.length - 1);
                  }
                }}
                onSubmitEditing={() => {
                  if (inputText.trim()) {
                    commitText(inputText);
                  } else {
                    onSubmitNext?.();
                  }
                }}
                placeholder={recipients.length === 0 ? placeholder : ""}
                placeholderTextColor={palette.textSubtle}
                autoCapitalize="none"
                autoCorrect={false}
                keyboardType="email-address"
                returnKeyType="next"
                blurOnSubmit={false}
                style={[styles.input, { color: palette.text }]}
              />
            </View>
          )}
        </View>

        {rightAccessory ? (
          <View style={styles.accessory}>{rightAccessory}</View>
        ) : null}
      </Pressable>

      {focused && suggestions.length > 0 ? (
        <View
          style={[
            styles.suggestionsBox,
            {
              backgroundColor: palette.surfaceMuted,
            },
          ]}
        >
          {showingFrequent ? (
            <Text
              style={[
                styles.suggestionsHeader,
                { color: palette.textSubtle },
              ]}
            >
              {t("compose:frequentContacts", {
                defaultValue: "Frequent contacts",
              })}
            </Text>
          ) : null}
          {suggestions.map((item, idx) => (
            <Pressable
              key={item.address}
              onPress={() => handlePickSuggestion(item)}
              style={({ pressed }) => [
                styles.suggestionRow,
                idx < suggestions.length - 1
                  ? {
                      borderBottomWidth: StyleSheet.hairlineWidth,
                      borderBottomColor: palette.listDivider,
                    }
                  : undefined,
                {
                  backgroundColor: pressed
                    ? palette.rowPressBg
                    : "transparent",
                },
              ]}
            >
              <View style={styles.suggestionTextWrap}>
                {item.name ? (
                  <Text
                    style={[styles.suggestionName, { color: palette.text }]}
                    numberOfLines={1}
                  >
                    {item.name}
                  </Text>
                ) : null}
                <Text
                  style={[
                    styles.suggestionAddr,
                    { color: item.name ? palette.textMuted : palette.text },
                  ]}
                  numberOfLines={1}
                >
                  {item.address}
                </Text>
              </View>
              <Ionicons name="add-circle-outline" size={18} color={palette.primary} />
            </Pressable>
          ))}
        </View>
      ) : null}
    </View>
  );
});

const styles = StyleSheet.create({
  wrapper: {
    borderBottomWidth: StyleSheet.hairlineWidth,
  },
  row: {
    flexDirection: "row",
    alignItems: "center",
    minHeight: 46,
    paddingHorizontal: 16,
    paddingVertical: 6,
    gap: 8,
  },
  label: {
    fontSize: 14,
    fontWeight: "500",
    minWidth: 46,
  },
  fieldBody: {
    flex: 1,
    justifyContent: "center",
  },
  collapsedText: {
    fontSize: 15,
    paddingVertical: 6,
  },
  chipsWrap: {
    flexDirection: "row",
    flexWrap: "wrap",
    alignItems: "center",
    gap: 6,
  },
  chip: {
    flexDirection: "row",
    alignItems: "center",
    maxWidth: "100%",
    paddingLeft: 10,
    paddingRight: 6,
    paddingVertical: 5,
    borderRadius: 14,
    gap: 5,
  },
  chipLabelPress: {
    flexShrink: 1,
  },
  chipText: {
    fontSize: 13.5,
    fontWeight: "500",
    maxWidth: 200,
  },
  input: {
    flexGrow: 1,
    minWidth: 110,
    fontSize: 15,
    paddingVertical: 6,
  },
  accessory: {
    alignSelf: "center",
  },
  suggestionsBox: {
    marginHorizontal: 14,
    marginBottom: 8,
    borderRadius: 14,
    overflow: "hidden",
  },
  suggestionsHeader: {
    fontSize: 11.5,
    fontWeight: "600",
    paddingHorizontal: 12,
    paddingTop: 9,
    paddingBottom: 3,
    textTransform: "uppercase",
    letterSpacing: 0.3,
  },
  suggestionRow: {
    flexDirection: "row",
    alignItems: "center",
    justifyContent: "space-between",
    paddingHorizontal: 12,
    paddingVertical: 10,
    gap: 10,
  },
  suggestionTextWrap: {
    flex: 1,
    gap: 2,
  },
  suggestionName: {
    fontSize: 14,
    fontWeight: "600",
  },
  suggestionAddr: {
    fontSize: 13,
  },
});
