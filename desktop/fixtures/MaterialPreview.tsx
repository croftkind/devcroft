import { cleanup, mount, Scroll } from "nsh";
import { HostBridge } from "devcroft/native";
import { UiGallery } from "../ui/Gallery";
import { systemOpaqueSurfaces } from "../ui/glass";

// Exercise real AppKit controls and the display observer without opening a workspace.
mount(() => {
  const observer = HostBridge.observeDisplayOptions(value => systemOpaqueSurfaces.set(value));
  cleanup(() => observer.close());
  systemOpaqueSurfaces.set(HostBridge.prefersOpaqueSurfaces());
  return <Scroll class="flex-1 bg-background" contentClass="p-4"><UiGallery /></Scroll>;
});
