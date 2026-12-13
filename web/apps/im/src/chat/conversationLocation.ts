const referencePattern = /^conv_[0-9a-f]{64}$/;
export const conversationListPath = '/im';
const conversationPathPrefix = `${conversationListPath}/c/`;

/** Checks the version-1 opaque address format before any dialog lookup. */
export function isConversationLinkToken(value: string): boolean {
  return referencePattern.test(value);
}

/** Produces an opaque address for a server-owned conversation without exposing participant IDs. */
export async function conversationLinkToken(appId: string, key: string): Promise<string> {
  const input = new TextEncoder().encode(JSON.stringify(['web-im-conversation-v1', appId, key]));
  const digest = new Uint8Array(await crypto.subtle.digest('SHA-256', input));
  return `conv_${Array.from(digest, (byte) => byte.toString(16).padStart(2, '0')).join('')}`;
}

/** Formats an internally resolved conversation path on the current origin. */
export function conversationLinkPath(token: string): string {
  return `${conversationPathPrefix}${token}`;
}

/** Extracts only the exact path shape recognized by the browser application. */
export function readConversationLink(pathname: string): string | null {
  if (!pathname.startsWith(conversationPathPrefix)) return null;
  const token = pathname.slice(conversationPathPrefix.length);
  return isConversationLinkToken(token) ? token : null;
}

/** Reads the optional canonical i64 locator without sending it to the web server. */
export function readConversationMessage(hash: string): string | undefined {
  const match = /^#message=([1-9][0-9]{0,18})$/.exec(hash);
  return match && BigInt(match[1]) <= 9223372036854775807n ? match[1] : undefined;
}
