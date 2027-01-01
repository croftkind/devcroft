import { buttonPressClass } from "./motion";
import { isMacos } from "./glass";

export const toolbarButtonClass = `min-h-7 shrink-0 flex-row items-center justify-center gap-1.5 rounded-full border border-transparent px-2.5 hover:bg-dev-glass-hover active:bg-dev-glass-pressed selected:bg-dev-glass-selected focus-visible:border-dev-focus ${buttonPressClass}`;
export const glassControlClass = isMacos
  ? toolbarButtonClass
  : `${toolbarButtonClass} border-dev-toolbar-outline bg-dev-toolbar shadow-lg`;
export const headerIconButtonClass = `${glassControlClass} h-8 w-8 px-0 active:scale-95 motion-reduce:active:scale-100`;
export const headerPillButtonClass = `${glassControlClass} min-h-8`;
