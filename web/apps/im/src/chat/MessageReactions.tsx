import { useId, useLayoutEffect, useRef, useState } from 'react';
import { messageReactionEmojis, type MessageReaction, type MessageReactionEmoji } from './contracts';

interface Props {
  reactions: MessageReaction[];
  pending: boolean;
  onSelect?: (emoji: MessageReactionEmoji, remove: boolean) => void;
}

/** Shows the authoritative emoji counts and lets the reader add or remove a selection. */
export function MessageReactions({ reactions, pending, onSelect }: Props) {
  const [open, setOpen] = useState(false);
  const trigger = useRef<HTMLButtonElement>(null);
  const firstChoice = useRef<HTMLButtonElement>(null);
  const picker = useId();
  useLayoutEffect(() => {
    if (open && !pending) firstChoice.current?.focus();
  }, [open, pending]);
  /** Closes the picker before submitting the explicit desired selection. */
  function select(emoji: MessageReactionEmoji, remove: boolean) {
    setOpen(false);
    trigger.current?.focus();
    onSelect?.(emoji, remove);
  }

  return <div className="message-reactions" aria-label="消息回应" onKeyDown={(event) => {
    if (event.key === 'Escape' && open) {
      event.stopPropagation();
      setOpen(false);
      trigger.current?.focus();
    }
  }} onBlur={(event) => {
    if (event.relatedTarget && !event.currentTarget.contains(event.relatedTarget)) setOpen(false);
  }}>
    {reactions.map(({ emoji, count, chosen }) => onSelect
      ? <button key={emoji} type="button" className="reaction-chip" aria-pressed={chosen} disabled={pending}
        aria-label={`${chosen ? '移除' : '添加'}回应 ${emoji}，${count} 人`} onClick={() => select(emoji, chosen)}>{emoji} {count}</button>
      : <span key={emoji} className="reaction-chip">{emoji} {count}</span>)}
    <button ref={trigger} type="button" className="reply-message reaction-trigger" disabled={pending || !onSelect}
      aria-label={onSelect ? '回应这条消息' : '回应这条消息（当前版本暂不可用）'}
      title={onSelect ? undefined : '当前消息组件版本暂不支持回应'}
      aria-expanded={onSelect ? open : undefined} aria-controls={onSelect ? picker : undefined}
      onClick={() => setOpen(!open)}>☺<span aria-hidden="true">+</span></button>
    {onSelect && <div id={picker} className="reaction-picker" role="group" aria-label="选择回应表情" hidden={!open || pending}>
      {messageReactionEmojis.map((emoji, index) => {
        const chosen = reactions.some((reaction) => reaction.emoji === emoji && reaction.chosen);
        return <button key={emoji} ref={index === 0 ? firstChoice : undefined} type="button" className="reaction-chip" aria-pressed={chosen}
          aria-label={`${chosen ? '移除' : '添加'}回应 ${emoji}`} onClick={() => select(emoji, chosen)}>{emoji}</button>;
      })}
    </div>}
  </div>;
}
