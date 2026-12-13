import { useEffect, useRef, useState } from 'react';
import type { PrivateChatService } from './PrivateChatService';

const refreshMs = 2_500;
const idleMs = 4_000;
const expireMs = 5_000;

/** Tracks ephemeral typing while a conversation is visible and connected. */
export function useConversationTyping(service: PrivateChatService, reference: string | null) {
  const [typing, setTyping] = useState<{ reference: string; count: number } | null>(null);
  const onActivity = useRef<(active: boolean) => void>(() => {});
  useEffect(() => {
    setTyping(null);
    if (!reference) return;
    let sentAt: number | undefined;
    let idle: ReturnType<typeof setTimeout> | undefined;
    const typists = new Map<string, ReturnType<typeof setTimeout>>();
    let subscribed = true;

    /** Input status is best effort and never enters the message outbox. */
    const publish = (active: boolean) => {
      void service.setTyping(reference, active).catch(() => console.debug('im_conversation_typing_unavailable'));
    };
    /** Stops a local typing session after submit, idle or leaving the conversation. */
    const stop = () => {
      clearTimeout(idle);
      if (sentAt === undefined) return;
      sentAt = undefined;
      publish(false);
    };
    /** Clears all active indications when the conversation leaves the visible view. */
    const clearTypists = () => {
      for (const expiry of typists.values()) clearTimeout(expiry);
      typists.clear();
    };
    /** Cancels both transient signals when the browser tab is hidden. */
    const onVisibility = () => {
      if (!document.hidden) return;
      stop();
      clearTypists();
      setTyping(null);
    };
    onActivity.current = (active) => {
      if (!active || document.hidden) { stop(); return; }
      const now = performance.now();
      if (sentAt === undefined || now - sentAt >= refreshMs) {
        sentAt = now;
        publish(true);
      }
      clearTimeout(idle);
      idle = setTimeout(stop, idleMs);
    };
    const unsubscribe = service.subscribeTyping(reference, (userId, active) => {
      if (!subscribed || document.hidden) return;
      clearTimeout(typists.get(userId));
      if (active) {
        typists.set(userId, setTimeout(() => {
          typists.delete(userId);
          setTyping({ reference, count: typists.size });
        }, expireMs));
      } else {
        typists.delete(userId);
      }
      setTyping({ reference, count: typists.size });
    });
    document.addEventListener('visibilitychange', onVisibility);
    return () => {
      subscribed = false;
      document.removeEventListener('visibilitychange', onVisibility);
      unsubscribe?.();
      clearTypists();
      stop();
      onActivity.current = () => {};
    };
  }, [service, reference]);
  return { count: typing?.reference === reference ? typing.count : 0, activity: onActivity };
}
