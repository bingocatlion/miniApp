import { useEffect, useState, type DragEvent } from 'react';
import { dragEventHasFiles } from '../ported/tweb/mediaPaste';

/** Handles a browser file drag within one drop target, keeping hover state scoped to the active view. */
export function useFileDropTarget(onFiles?: (files: File[]) => void, scope: string | null = '') {
  const [hoveredScope, setHoveredScope] = useState<string | null>(null);

  useEffect(() => { setHoveredScope(null); }, [scope]);

  /** Accepts files only and leaves native text dragging alone. */
  const allowDrag = (event: DragEvent<HTMLElement>) => {
    if (event.defaultPrevented || !dragEventHasFiles(event.nativeEvent)) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = onFiles ? 'copy' : 'none';
    if (onFiles) setHoveredScope(scope);
  };

  /** Keeps the target active while crossing its descendants. */
  const onDragLeave = (event: DragEvent<HTMLElement>) => {
    if (event.relatedTarget instanceof Node && event.currentTarget.contains(event.relatedTarget)) return;
    setHoveredScope(null);
  };

  /** Stages the files once without letting the browser open them as a navigation. */
  const onDrop = (event: DragEvent<HTMLElement>) => {
    if (event.defaultPrevented || !dragEventHasFiles(event.nativeEvent)) return;
    event.preventDefault();
    setHoveredScope(null);
    const files = Array.from(event.dataTransfer.files);
    if (files.length > 0) onFiles?.(files);
  };

  return { isDragging: !!onFiles && scope !== null && hoveredScope === scope,
    handlers: { onDragEnter: allowDrag, onDragOver: allowDrag, onDragLeave, onDrop } };
}
