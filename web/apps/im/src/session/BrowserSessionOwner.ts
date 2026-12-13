import { acquireBrowserSessionLease, type BrowserSessionLease } from './browserSessionLease';

/** Holds device ownership across authentication, IM connection and explicit logout. */
export class BrowserSessionOwner {
  private lease: BrowserSessionLease | null = null;
  private opening: Promise<unknown> | null = null;
  private closing: Promise<void> | null = null;
  private generation = 0;
  /** Injects the browser coordination boundary for isolated lifecycle tests. */
  constructor(private readonly acquire: (deviceId: string) => Promise<BrowserSessionLease> = acquireBrowserSessionLease) {}

  /** Acquires ownership before allowing authentication and retains it after success. */
  authenticate<T>(deviceId: string, authenticate: () => Promise<T>): Promise<T> {
    if (this.closing) return Promise.reject(new Error('登录正在结束，请稍后重试。'));
    if (this.opening || this.lease) return Promise.reject(new Error('当前页面已有登录或会话，请先退出。'));
    const generation = this.generation;
    const opening = (async () => {
      this.lease = await this.acquire(deviceId);
      try {
        if (generation !== this.generation) throw new Error('登录已取消，请重试。');
        console.debug('im_tab_authentication_started');
        const value = await authenticate();
        if (generation !== this.generation) throw new Error('登录已取消，请重试。');
        return value;
      } catch (error) { await this.releaseLease(); throw error; }
    })();
    this.opening = opening;
    return opening.finally(() => { if (this.opening === opening) this.opening = null; });
  }

  /** Continues a multi-step authentication on its held lease, including on a recoverable rejection. */
  continueAuthentication<T>(authenticate: () => Promise<T>): Promise<T> {
    if (this.closing || this.opening || !this.lease) {
      return Promise.reject(new Error('当前注册会话不可用，请返回登录后重试。'));
    }
    const generation = this.generation;
    const opening = Promise.resolve().then(async () => {
      if (generation !== this.generation) throw new Error('登录已取消，请重试。');
      const value = await authenticate();
      if (generation !== this.generation) throw new Error('登录已取消，请重试。');
      return value;
    });
    this.opening = opening;
    return opening.finally(() => { if (this.opening === opening) this.opening = null; });
  }

  /** Releases ownership only after the caller has closed IM and any in-flight authentication has ended. */
  release(): Promise<void> {
    if (this.closing) return this.closing;
    ++this.generation;
    const closing = (async () => {
      // Authentication failures belong to the login caller; cleanup still waits for that operation to end.
      await Promise.allSettled(this.opening ? [this.opening] : []);
      await this.releaseLease();
    })().finally(() => { if (this.closing === closing) this.closing = null; });
    this.closing = closing;
    return closing;
  }

  /** Drops the lock only once the browser confirms that its held callback has finished. */
  private async releaseLease(): Promise<void> {
    await this.lease?.release();
    this.lease = null;
  }
}
