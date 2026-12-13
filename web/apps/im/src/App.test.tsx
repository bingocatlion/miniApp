import { render, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import App from './App';

describe('IM application shell', () => {
  it('should_expose_keyboard_skip_link_and_named_conversation_landmark', () => {
    // given
    render(<App />);

    // when
    const skipLink = screen.getByRole('link', { name: '跳转到会话列表' });
    const conversationList = screen.getByRole('navigation', { name: '会话列表' });

    // then
    expect(skipLink).toHaveAttribute('href', '#conversation-list');
    expect(conversationList).toHaveAttribute('id', 'conversation-list');
  });
});
