import { useRef, type KeyboardEvent } from 'react';

/** Recognizes candidate keys even when the browser has already ended composition. */
export function isImeKey(event: KeyboardEvent, composing: boolean) {
  return composing || event.nativeEvent.isComposing || event.keyCode === 229;
}

/** Shares input method handling and keyboard result navigation across search dialogs. */
export function useSearchKeyboard(disabled: boolean) {
  const input = useRef<HTMLInputElement>(null);
  const results = useRef<HTMLUListElement>(null);
  const composing = useRef(false);

  /** Keeps Enter inside the input method until composition is finished. */
  function onInputKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (event.key === 'Enter' && isImeKey(event, composing.current)) event.preventDefault();
  }

  /** Keeps candidate Escape out of native dialog dismissal and moves focus between search results. */
  function onResultsKeyDown(event: KeyboardEvent<HTMLDialogElement>) {
    if (event.key === 'Escape' && isImeKey(event, composing.current)) {
      event.preventDefault();
      return;
    }
    if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
    if (disabled || isImeKey(event, composing.current) || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    const query = input.current;
    if (!query || !results.current) return;
    const buttons = Array.from(results.current.querySelectorAll<HTMLButtonElement>('button:not(:disabled)'));
    if (!buttons.length) return;
    const current = buttons.findIndex((button) => button === event.target);
    if (current === -1 && event.target !== query) return;
    const forward = event.key === 'ArrowDown';
    const next = current === -1 && !forward ? buttons.at(-1) : buttons[current + (forward ? 1 : -1)];
    event.preventDefault();
    (next ?? query).focus();
  }

  /** Starts guarding submissions for the active input method session. */
  function onCompositionStart() { composing.current = true; }

  /** Restores normal search submission and navigation. */
  function onCompositionEnd() { composing.current = false; }

  return {
    composing, results, onResultsKeyDown,
    inputProps: { ref: input, onCompositionStart, onCompositionEnd, onKeyDown: onInputKeyDown },
  };
}
