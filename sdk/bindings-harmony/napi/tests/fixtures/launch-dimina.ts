// Models only Harmony OS-backed app and package operations. Tests import the real
// Dimina 1.8.0 config classes and DMPMap alongside this process-local substitute.
import { common } from '@kit.AbilityKit';
import { DMPAppConfig } from './src/main/ets/DApp/config/DMPAppConfig';
import { DMPLaunchConfig } from './src/main/ets/DApp/config/DMPLaunchConfig';
export { DMPAppConfig, DMPLaunchConfig };
export { DMPOpenType } from './src/main/ets/DApp/config/DMPLaunchConfig';
export { DMPMap } from './src/main/ets/Utils/DMPMap';

export interface DMPMiniProgramVersionInfo {
  appId: string;
  name: string;
  path: string;
  versionCode: number;
  versionName: string;
  hostManaged?: boolean;
}

export class DMPApp {
  lastConfig?: DMPLaunchConfig;
  registeredTicket?: string;
  presentationCompleted: boolean = false;

  constructor(public appConfig: DMPAppConfig) {}

  /** startDimina starts the package loader and invokes the void launch API. */
  async startDimina(_context: common.UIAbilityContext, config: DMPLaunchConfig): Promise<void> {
    this.launch(config);
  }

  /** Only the completion callback communicates successful presentation. */
  launch(config: DMPLaunchConfig): void {
    if (!this.registeredTicket) throw new Error('module registration must precede launch');
    this.lastConfig = config;
    const manager = DMPAppManager.sharedInstance();
    const success = !manager.failNextLaunch;
    manager.failNextLaunch = false;
    setTimeout(() => {
      const completion = config.completion;
      config.completion = undefined;
      this.presentationCompleted = success;
      completion?.(success);
    }, 2);
  }

  /** Finishes the window-owned runtime and clears the manager's current app. */
  async closeMiniProgram(): Promise<void> { await this.closeDimina(); }

  /** Can also close a failed or retained runtime without a visible route. */
  async closeDimina(): Promise<void> { DMPAppManager.sharedInstance().apps.delete(this.appConfig.appId); }
}

export class DMPAppManager {
  private static singleton = new DMPAppManager();
  readonly apps = new Map<string, DMPApp>();
  readonly operations: string[] = [];
  readonly configLogs: string[] = [];
  failNextMutation = false;
  failNextLaunch = false;
  private busy = false;

  /** The real manager shares one operation flag across every app. */
  static sharedInstance(): DMPAppManager { return DMPAppManager.singleton; }

  /** Looks up the actual current runtime by its canonical identity. */
  existApp(appId: string): DMPApp | null { return this.apps.get(appId) ?? null; }

  /** Matches the pinned manager's JSON log and reuse of an existing config. */
  appWithConfig(config: DMPAppConfig): DMPApp {
    this.configLogs.push(JSON.stringify(config));
    const found = this.existApp(config.appId);
    if (found) return found;
    const app = new DMPApp(config);
    this.apps.set(config.appId, app);
    return app;
  }

  /** Mutates a local package using the same global exclusion as uninstall. */
  async installMiniProgram(appId: string, _packagePath: string): Promise<DMPMiniProgramVersionInfo> {
    await this.mutate(`install ${appId}`);
    return { appId, name: 'Demo', path: 'pages/index', versionCode: 1, versionName: '1.0.0' };
  }

  /** Checks serialization independently from the wrapper. */
  async uninstallMiniProgram(appId: string, clearUserData = false): Promise<void> {
    await this.mutate(`uninstall ${appId} ${clearUserData}`);
  }

  /** Holds the global flag until the asynchronous request settles. */
  private async mutate(description: string): Promise<void> {
    if (this.busy) throw new Error('another mini program operation is in progress');
    this.busy = true;
    this.operations.push(description);
    try {
      await new Promise<void>((resolve) => setTimeout(resolve, 6));
      if (this.failNextMutation) {
        this.failNextMutation = false;
        throw new Error('fixture mutation failed');
      }
    } finally {
      this.busy = false;
    }
  }
}
