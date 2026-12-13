import { useEffect, useState } from 'react';

/** The visible unscaled chat frame, expressed as React CSS pixel values. */
interface ChatViewportFrame {
  height: number;
  top: number;
}

/** Keeps the chat frame aligned with keyboard-induced viewport height and offset changes. */
export function useChatViewport(): ChatViewportFrame | undefined {
  const [frame, setFrame] = useState<ChatViewportFrame>();
  useEffect(() => {
    const viewport = window.visualViewport;
    if (!viewport) return;
    let pending: number | undefined;
    /** Updates only local layout state; draft text and the active DOM input remain intact. */
    const changed = () => {
      const height = viewport.height;
      const top = viewport.offsetTop;
      setFrame(viewport.scale === 1 && Number.isFinite(height) && height > 0 && Number.isFinite(top) && top >= 0
        ? { height, top } : undefined);
    };
    /** Coalesces keyboard animation and viewport panning into one read per browser frame. */
    const schedule = () => {
      if (pending !== undefined) return;
      pending = requestAnimationFrame(() => { pending = undefined; changed(); });
    };
    changed();
    viewport.addEventListener('resize', schedule);
    viewport.addEventListener('scroll', schedule);
    return () => {
      viewport.removeEventListener('resize', schedule);
      viewport.removeEventListener('scroll', schedule);
      if (pending !== undefined) cancelAnimationFrame(pending);
    };
  }, []);
  return frame;
}
