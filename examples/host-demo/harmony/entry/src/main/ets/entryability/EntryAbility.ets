import { common, UIAbility } from '@kit.AbilityKit';
import { window } from '@kit.ArkUI';
import { DMPApp } from '@didi-dimina/dimina';
import { DMPEntryContext } from '@didi-dimina/dimina/src/main/ets/DApp/config/DMPEntryContext';

/** Supplies the ability and window to the process-wide Dimina runtime. */
export default class EntryAbility extends UIAbility {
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
