import {
  requireNativeModule,
  requireNativeView,
  type EventSubscription,
} from "expo";
import type { ViewProps } from "react-native";

export interface CoreEventPayload {
  json: string;
}

export interface MailxBodyLinkPressEvent {
  nativeEvent: {
    emailId: string;
    index: number;
    token: string;
  };
}

export interface MailxBodyLoadedEvent {
  nativeEvent: {
    url: string;
  };
}

export interface MailxBodyErrorEvent {
  nativeEvent: {
    message: string;
  };
}

export interface MailxBodyContentHeightEvent {
  nativeEvent: {
    height: number;
    clamped?: boolean;
  };
}

export interface MailxBodyViewProps extends ViewProps {
  bodyUrl: string | null;
  darkMode?: boolean;
  bottomInset?: number;
  autoHeight?: boolean;
  onLinkPress?: (event: MailxBodyLinkPressEvent) => void;
  onBodyLoaded?: (event: MailxBodyLoadedEvent) => void;
  onBodyError?: (event: MailxBodyErrorEvent) => void;
  onContentHeightChange?: (event: MailxBodyContentHeightEvent) => void;
}

export type WebAuthSessionResult =
  | { type: "success"; url: string }
  | { type: "cancel" };

interface MailxCoreBridgeNativeModule {
  initCore(dataDir?: string | null): Promise<string>;
  shutdownCore(): Promise<string>;
  invoke(command: string, payloadJson: string): Promise<string>;
  copyToClipboard(text: string): void;
  copySensitiveToClipboard?(text: string): void;
  openExternalUrl(url: string): Promise<boolean>;
  openWebAuthSession(
    url: string,
    callbackScheme: string,
  ): Promise<WebAuthSessionResult>;
  cancelWebAuthSession(): void;
  previewFile(path: string): Promise<boolean>;
  shareFile(path: string): Promise<boolean>;
  beginBackgroundDrain(timeoutSeconds: number): Promise<void>;
  addListener(
    eventName: "onCoreEvent",
    listener: (event: CoreEventPayload) => void,
  ): EventSubscription;
}

const nativeModule =
  requireNativeModule<MailxCoreBridgeNativeModule>("MailxCoreBridge");

export const MailxBodyView =
  requireNativeView<MailxBodyViewProps>("MailxCoreBridge");

export async function initCore(dataDir?: string | null): Promise<string> {
  return nativeModule.initCore(dataDir ?? null);
}

export async function shutdownCore(): Promise<string> {
  return nativeModule.shutdownCore();
}

export async function invokeRaw(
  command: string,
  payloadJson = "{}",
): Promise<string> {
  return nativeModule.invoke(command, payloadJson);
}

export function copyToClipboard(text: string): void {
  nativeModule.copyToClipboard(text);
}

export function copySensitiveToClipboard(text: string): void {
  if (typeof nativeModule.copySensitiveToClipboard === "function") {
    nativeModule.copySensitiveToClipboard(text);
  } else {
    nativeModule.copyToClipboard(text);
  }
}

export async function openExternalUrl(url: string): Promise<boolean> {
  return nativeModule.openExternalUrl(url);
}

export async function openWebAuthSession(
  url: string,
  callbackScheme = "mailx",
): Promise<WebAuthSessionResult> {
  return nativeModule.openWebAuthSession(url, callbackScheme);
}

export function cancelWebAuthSession(): void {
  if (typeof nativeModule.cancelWebAuthSession === "function") {
    nativeModule.cancelWebAuthSession();
  }
}

export async function previewFile(path: string): Promise<boolean> {
  return nativeModule.previewFile(path);
}

export async function shareFile(path: string): Promise<boolean> {
  return nativeModule.shareFile(path);
}

export async function beginBackgroundDrain(
  timeoutSeconds = 12,
): Promise<void> {
  return nativeModule.beginBackgroundDrain(timeoutSeconds);
}

export function subscribeCoreEvents(
  listener: (json: string) => void,
): EventSubscription {
  return nativeModule.addListener("onCoreEvent", (event) => {
    listener(event.json);
  });
}
