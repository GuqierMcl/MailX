import { isOAuthCallbackSystemPath } from "@/features/accounts/oauth-helpers";

/**
 * Intercepts native OAuth custom-scheme redirects (`mailx://oauth/callback`)
 * before Expo Router resolves them as routes, so Android stays on the active
 * `/accounts/add` screen while `MailxCoreBridgeModule`'s `OnNewIntent`
 * delivers the callback URL to the awaiting OAuth session.
 */
export function redirectSystemPath({
  path,
}: {
  path: string;
  initial: boolean;
}): string {
  if (isOAuthCallbackSystemPath(path)) {
    return "";
  }
  return path;
}
