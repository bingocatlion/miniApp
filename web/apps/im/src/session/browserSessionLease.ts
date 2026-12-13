/** Retains the browser's Web Lock until the owning Auth/IM lifecycle has closed. */
export interface BrowserSessionLease { release(): Promise<void> }

/** Acquires exclusive use of a persistent device before any Auth mutation or Wire2 configuration. */
export function acquireBrowserSessionLease(deviceId: string, locks: LockManager = navigator.locks): Promise<BrowserSessionLease> {
  return new Promise((resolve, reject) => {
    let finish!: () => void;
    const held = new Promise<void>((done) => { finish = done; });
    const completed = locks.request(`mp-im-active-device-v1:${deviceId}`, { mode: 'exclusive', ifAvailable: true }, async (lock) => {
      if (!lock) {
        console.debug('im_tab_lease_unavailable');
        throw new Error('消息已在同一浏览器的其他标签页打开，请先在该页面退出。');
      }
      console.debug('im_tab_lease_acquired');
      resolve({ async release() { finish(); await completed; console.debug('im_tab_lease_released'); } });
      await held;
    });
    void completed.catch(reject);
  });
}
