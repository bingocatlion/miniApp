import { common } from '@kit.AbilityKit';
import { DMPApp, DMPAppConfig, DMPAppManager, DMPLaunchConfig, DMPMap, DMPMiniProgramVersionInfo,
  DMPOpenType } from '@didi-dimina/dimina';

/** The signed SDK subset consumed by the Dimina host. */
export interface MpLaunchSdk {
  prepareLaunch(selector: string): Promise<MpHostLaunchPlan>;
  verifyLaunchTicket(ticket: string, appId: string): number;
  closeLaunchTicket(ticket: string, appId: string): void;
}

/** The admission response can omit canonical identity or credentials on refusal. */
export interface MpHostLaunchPlan {
  allowed: boolean;
  app_id?: string | null;
  reason?: string | null;
  action?: string | null;
  ticket?: string | null;
  manifest_url?: string | null;
  entry_path?: string | null;
}

/** Lets the host initialize its Dimina router and register the extensions for this ticket. */
export type MpConfigureMiniProgram = (app: DMPApp, ticket: string) => void;

/** A host-owned presentation. Retire it when the host's Dimina route is detached. */
export interface MpMiniProgramLaunch {
  readonly appId: string;
  close(): Promise<void>;
  containerDidClose(): Promise<void>;
}

/** The reason and action returned by distribution. */
export class MpLaunchRefusalDetails {
  readonly reason: string | null;
  readonly action: string | null;

  constructor(reason: string | null, action: string | null) {
    this.reason = reason;
    this.action = action;
  }
}

/** Failed admission and the result of any required package removal. */
export class MpLaunchRefused extends Error {
  readonly code: number = 9018;
  readonly errorKey: string = 'sdk.launch_refused';
  readonly details: MpLaunchRefusalDetails;
  readonly uninstallFailed: boolean;

  constructor(reason: string | null, action: string | null, uninstallFailed: boolean) {
    super('Mini-program launch refused');
    this.name = 'LaunchRefused';
    this.details = new MpLaunchRefusalDetails(reason, action);
    this.uninstallFailed = uninstallFailed;
  }
}

// Dimina's package operations are exclusive across its process-wide manager.
let pending: Promise<void> = Promise.resolve();
const activeLaunches: Map<string, OwnedLaunch> = new Map();

/** Keeps later operations runnable after any prior refusal or native failure. */
function enqueue<T>(work: () => Promise<T>): Promise<T> {
  const result = pending.then(work);
  pending = result.then((): void => {}, (): void => {});
  return result;
}

/** Identifies canonical IDs for package mutation without treating a selector as a package name. */
function canonicalAppId(value: string | null | undefined): boolean {
  return typeof value === 'string' && /^mp_app_[0-9A-HJKMNP-TV-Z]{26}$/.test(value);
}

/** Invalidates only this receipt and treats an already expired or revoked ticket as closed. */
function releaseTicket(sdk: MpLaunchSdk, appId: string, ticket: string): void {
  const code = sdk.verifyLaunchTicket(ticket, appId);
  if (code === 1302) return;
  if (code !== 0) throw new Error('Dimina launch ticket verification failed');
  try {
    sdk.closeLaunchTicket(ticket, appId);
  } catch (_) {
    if (sdk.verifyLaunchTicket(ticket, appId) !== 1302) throw new Error('Dimina launch ticket cleanup failed');
  }
}

class OwnedLaunch implements MpMiniProgramLaunch {
  readonly appId: string;
  private readonly app: DMPApp;
  private readonly sdk: MpLaunchSdk;
  private readonly config: DMPLaunchConfig;
  private ticket: string | undefined;

  constructor(appId: string, app: DMPApp, sdk: MpLaunchSdk, ticket: string, config: DMPLaunchConfig) {
    this.appId = appId;
    this.app = app;
    this.sdk = sdk;
    this.ticket = ticket;
    this.config = config;
  }

  /** Exits a visible app through Dimina's normal navigation lifecycle. */
  close(): Promise<void> {
    return enqueue(() => this.closeInQueue(false));
  }

  /** Retires a detached presentation, including Dimina's background-retained capsule close. */
  async containerDidClose(): Promise<void> {
    this.retireTicket();
    await enqueue(() => this.closeInQueue(true));
  }

  /** Called only inside the shared queue and guarded by the original DMPApp identity. */
  async closeInQueue(detached: boolean): Promise<void> {
    if (detached) this.retireTicket();
    if (DMPAppManager.sharedInstance().existApp(this.appId) === this.app) {
      try {
        if (detached) await this.app.closeDimina();
        else await this.app.closeMiniProgram();
      } catch (_) {
        throw new Error('Dimina mini-program close failed');
      }
    }
    this.retireTicket();
    if (activeLaunches.get(this.appId) === this) activeLaunches.delete(this.appId);
  }

  /** Releases the exact original ticket and clears the launch fields on the retired instance. */
  private retireTicket(): void {
    if (this.ticket === undefined) return;
    releaseTicket(this.sdk, this.appId, this.ticket);
    this.ticket = undefined;
    this.config.query?.set('__mpt', '');
    this.app.appConfig.updateManifestUrl = undefined;
  }
}

/** Starts the pinned cold-load path, waiting for the route callback rather than the loader Promise. */
function present(app: DMPApp, context: common.UIAbilityContext, config: DMPLaunchConfig): Promise<void> {
  return new Promise<void>((resolve, reject) => {
    config.completion = (success: boolean): void => {
      if (success) resolve();
      else reject(new Error('Dimina mini-program startup failed'));
    };
    app.startDimina(context, config).catch((): void => {
      config.completion = undefined;
      reject(new Error('Dimina mini-program startup failed'));
    });
  });
}

/** Uses the application's signed SDK and one process-wide Dimina operation queue. */
export class MpMiniProgramHost {
  private readonly sdk: MpLaunchSdk;
  private readonly configureApp: MpConfigureMiniProgram;

  constructor(sdk: MpLaunchSdk, configureApp: MpConfigureMiniProgram) {
    this.sdk = sdk;
    this.configureApp = configureApp;
  }

  /** Checks the signed release decision before creating, configuring or presenting a Dimina app. */
  startMiniProgram(context: common.UIAbilityContext, selector: string, appName: string): Promise<MpMiniProgramLaunch> {
    return enqueue(() => this.startInQueue(context, selector, appName));
  }

  /** Applies the refusal or presents an admitted release using a fresh runtime. */
  private async startInQueue(context: common.UIAbilityContext, selector: string, appName: string): Promise<MpMiniProgramLaunch> {
    const plan = await this.sdk.prepareLaunch(selector);
    const id = plan.app_id;
    if (!plan.allowed) {
      let uninstallFailed = false;
      if (plan.action === 'uninstall') {
        const target = id ?? selector;
        uninstallFailed = true;
        if (canonicalAppId(target)) {
          try {
            await this.uninstallInQueue(target, false);
            uninstallFailed = false;
          } catch (_) {
            // Preserve refusal and let the host decide whether to retry package removal.
          }
        }
      }
      throw new MpLaunchRefused(plan.reason ?? null, plan.action ?? null, uninstallFailed);
    }
    const ticket = plan.ticket;
    if (!id || !canonicalAppId(id) || !ticket) throw new Error('Invalid mini-program launch plan');

    let owned: OwnedLaunch | undefined;
    try {
      if (!plan.manifest_url || !plan.entry_path || this.sdk.verifyLaunchTicket(ticket, id) !== 0) {
        throw new Error('Invalid mini-program launch plan');
      }
      await activeLaunches.get(id)?.closeInQueue(false);
      const manager = DMPAppManager.sharedInstance();
      if (manager.existApp(id) !== null) throw new Error('Dimina app already belongs to another presentation');
      const app = manager.appWithConfig(new DMPAppConfig(appName, id));
      const config = new DMPLaunchConfig();
      config.openType = DMPOpenType.NavigateTo;
      config.appEntryPath = plan.entry_path;
      config.query = new DMPMap();
      config.query.set('__mpt', ticket);
      config.query.set('__mpa', id);
      owned = new OwnedLaunch(id, app, this.sdk, ticket, config);
      activeLaunches.set(id, owned);
      this.configureApp(app, ticket);
      // The manager logs its argument as JSON. The loader reads the live app config after creation.
      app.appConfig.updateManifestUrl = plan.manifest_url;
      await present(app, context, config);
      if (this.sdk.verifyLaunchTicket(ticket, id) !== 0) throw new Error('Launch ticket revoked during startup');
      return owned;
    } catch (_) {
      if (owned) await owned.closeInQueue(true);
      else releaseTicket(this.sdk, id, ticket);
      throw new Error('Dimina mini-program startup failed');
    }
  }

  /** Installs a local package alongside every queued launch or removal. */
  installMiniProgram(appId: string, packagePath: string): Promise<DMPMiniProgramVersionInfo> {
    return enqueue(async () => {
      const id = appId.trim();
      await activeLaunches.get(id)?.closeInQueue(false);
      try {
        return await DMPAppManager.sharedInstance().installMiniProgram(id, packagePath);
      } catch (_) {
        throw new Error('Dimina package installation failed');
      }
    });
  }

  /** Removes a package without deleting the user's data by default. */
  uninstallMiniProgram(appId: string, clearUserData: boolean = false): Promise<void> {
    return enqueue(() => this.uninstallInQueue(appId.trim(), clearUserData));
  }

  /** Closes the owned runtime and then applies Dimina's package removal. */
  private async uninstallInQueue(appId: string, clearUserData: boolean): Promise<void> {
    await activeLaunches.get(appId)?.closeInQueue(false);
    try {
      await DMPAppManager.sharedInstance().uninstallMiniProgram(appId, clearUserData);
    } catch (_) {
      throw new Error('Dimina package removal failed');
    }
  }
}
