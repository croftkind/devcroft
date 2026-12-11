import { View } from "nsh";
import { paneBorderStyle } from "./paneRegistry";
import type { PaneId } from "./navigationStore";

export function PaneFocusRing(props: { pane: PaneId }) {
  return () => {
    const style = paneBorderStyle(props.pane);
    return style && (
      <View
        accessibilityElementsHidden
        class="pointer-events-none absolute inset-0 z-20 border"
        style={style}
      />
    );
  };
}
