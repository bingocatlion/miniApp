import { act, renderHook, waitFor } from '@testing-library/react';
import { afterEach, expect, it, vi } from 'vitest';
import { useChatViewport } from './useChatViewport';

afterEach(() => vi.unstubAllGlobals());

it('should_coalesce_viewport_events_per_frame_and_cancel_pending_work_and_listeners_on_unmount', () => {
  const viewport=Object.assign(new EventTarget(),{height:844,offsetTop:0,scale:1});
  const callbacks=new Map<number,FrameRequestCallback>();
  const request=vi.fn((callback:FrameRequestCallback)=>{const id=callbacks.size+1;callbacks.set(id,callback);return id;});
  const cancel=vi.fn();
  vi.stubGlobal('visualViewport',viewport);
  vi.stubGlobal('requestAnimationFrame',request);
  vi.stubGlobal('cancelAnimationFrame',cancel);
  const {result,unmount}=renderHook(useChatViewport);
  expect(result.current).toEqual({height:844,top:0});
  act(()=>{
    viewport.height=420; viewport.dispatchEvent(new Event('resize'));
    viewport.height=400; viewport.offsetTop=24; viewport.dispatchEvent(new Event('scroll'));
    viewport.dispatchEvent(new Event('resize'));
  });
  expect(request).toHaveBeenCalledTimes(1);
  act(()=>callbacks.get(1)!(0));
  expect(result.current).toEqual({height:400,top:24});
  act(()=>viewport.dispatchEvent(new Event('resize')));
  expect(request).toHaveBeenCalledTimes(2);
  unmount();
  expect(cancel).toHaveBeenCalledExactlyOnceWith(2);
  viewport.dispatchEvent(new Event('resize'));
  viewport.dispatchEvent(new Event('scroll'));
  expect(request).toHaveBeenCalledTimes(2);
});

it('should_fall_back_to_css_for_empty_nonfinite_or_negative_visual_viewport_measurements', async () => {
  const viewport = Object.assign(new EventTarget(), { height: 844, offsetTop: 0, scale: 1 });
  vi.stubGlobal('visualViewport', viewport);
  const { result } = renderHook(useChatViewport);
  await waitFor(() => expect(result.current).toEqual({ height: 844, top: 0 }));
  for (const measurement of [
    { height: 0, offsetTop: 0 }, { height: -1, offsetTop: 0 },
    { height: NaN, offsetTop: 0 }, { height: Infinity, offsetTop: 0 },
    { height: 420, offsetTop: -1 }, { height: 420, offsetTop: NaN },
    { height: 420, offsetTop: Infinity },
  ]) {
    act(() => { Object.assign(viewport, measurement); viewport.dispatchEvent(new Event('resize')); });
    await waitFor(() => expect(result.current).toBeUndefined());
  }
  act(() => { viewport.height=420; viewport.offsetTop=24; viewport.dispatchEvent(new Event('resize')); });
  await waitFor(() => expect(result.current).toEqual({ height: 420, top: 24 }));
});
