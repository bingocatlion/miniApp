import { AbilityConstant, common, UIAbility, Want } from '@kit.AbilityKit';
import { window } from '@kit.ArkUI';
import { DMPApp } from '@didi-dimina/dimina';
import { DMPEntryContext } from '@didi-dimina/dimina/src/main/ets/DApp/config/DMPEntryContext';
import { privateImNotificationReference } from '../host/HostImController';

/** Supplies the ability and window to the process-wide Dimina runtime. */
export default class EntryAbility extends UIAbility {
  /** Records a notification delivered when the process is launched. */
  onCreate(want: Want, _launchParam: AbilityConstant.LaunchParam): void {
    this.captureNotification(want);
  }

  /** Records a notification delivered to the existing single-instance ability. */
  onNewWant(want: Want, _launchParam: AbilityConstant.LaunchParam): void {
    this.captureNotification(want);
  }

  /** Lets the shell handle queued notification navigation once the ability is visible. */
  onForeground(): void {
    AppStorage.setOrCreate('hostImAbilityForeground', true);
  }

  /** Marks the whole ability as backgrounded independently of route changes. */
  onBackground(): void {
    AppStorage.setOrCreate('hostImAbilityForeground', false);
  }

  /** Passes only the opaque private locator to the host page. */
  private captureNotification(want: Want): void {
    const reference = privateImNotificationReference(want.parameters?.['type'], want.parameters?.['session_ref']);
    if (reference) AppStorage.setOrCreate('hostImNotificationRef', reference);
  }

  /** Initializes Dimina before rendering the application shell. */
  onWindowStageCreate(windowStage: window.WindowStage): void {
    const entry: DMPEntryContext = {
      getContext: (): common.UIAbilityContext => this.context,
      getWindowStage: (): window.WindowStage => windowStage,
    };
    DMPApp.init(entry);
    windowStage.loadContent('pages/Index', (error): void => {
      if (error.code) this.context.terminateSelf();
    });
  }
}
