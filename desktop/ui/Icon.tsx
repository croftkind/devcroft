import { Image, token, type ImageAsset } from "nsh";
import agentsSvg from "../assets/icons/ui/agents.svg";
import userSvg from "../assets/icons/ui/user.svg";
import alertSvg from "../assets/icons/ui/alert.svg";
import fileSvg from "../assets/icons/ui/file.svg";
import stopSvg from "../assets/icons/ui/stop.svg";
import globeSvg from "../assets/icons/ui/globe.svg";
import gridSvg from "../assets/icons/ui/grid.svg";
import chatSvg from "../assets/icons/ui/chat.svg";
import bubbleSvg from "../assets/icons/ui/bubble.svg";
import toolSvg from "../assets/icons/ui/tool.svg";
import bookSvg from "../assets/icons/ui/book.svg";
import settingsSvg from "../assets/icons/ui/settings.svg";
import searchSvg from "../assets/icons/ui/search.svg";
import pinSvg from "../assets/icons/ui/pin.svg";
import lockSvg from "../assets/icons/ui/lock.svg";
import chevronSvg from "../assets/icons/ui/chevron.svg";
import chevronRightSvg from "../assets/icons/ui/chevron-right.svg";
import chevronUpSvg from "../assets/icons/ui/chevron-up.svg";
import rightSvg from "../assets/icons/ui/right.svg";
import barChartSvg from "../assets/icons/ui/bar-chart.svg";
import imageSvg from "../assets/icons/ui/image.svg";
import fileCodeSvg from "../assets/icons/ui/file-code.svg";
import plusSvg from "../assets/icons/ui/plus.svg";
import layersSvg from "../assets/icons/ui/layers.svg";
import branchSvg from "../assets/icons/ui/branch.svg";
import folderSvg from "../assets/icons/ui/folder.svg";
import terminalSvg from "../assets/icons/ui/terminal.svg";
import commandSvg from "../assets/icons/ui/command.svg";
import refreshSvg from "../assets/icons/ui/refresh.svg";
import swapSvg from "../assets/icons/ui/swap.svg";
import panelLeftSvg from "../assets/icons/ui/panel-left.svg";
import listViewSvg from "../assets/icons/ui/list-view.svg";
import panelRightSvg from "../assets/icons/ui/panel-right.svg";
import panelBottomSvg from "../assets/icons/ui/panel-bottom.svg";
import inboxSvg from "../assets/icons/ui/inbox.svg";
import slidersSvg from "../assets/icons/ui/sliders.svg";
import sparkSvg from "../assets/icons/ui/spark.svg";
import codeSvg from "../assets/icons/ui/code.svg";
import shieldSvg from "../assets/icons/ui/shield.svg";
import chipSvg from "../assets/icons/ui/chip.svg";
import replySvg from "../assets/icons/ui/reply.svg";
import clipSvg from "../assets/icons/ui/clip.svg";
import expandSvg from "../assets/icons/ui/expand.svg";
import eraserSvg from "../assets/icons/ui/eraser.svg";
import compactSvg from "../assets/icons/ui/compact.svg";
import sendSvg from "../assets/icons/ui/send.svg";
import arrowLeftSvg from "../assets/icons/ui/arrow-left.svg";
import externalLinkSvg from "../assets/icons/ui/external-link.svg";
import linkSvg from "../assets/icons/ui/link.svg";
import eyeSvg from "../assets/icons/ui/eye.svg";
import editSvg from "../assets/icons/ui/edit.svg";
import closeSvg from "../assets/icons/ui/close.svg";
import checkSvg from "../assets/icons/ui/check.svg";
import pauseSvg from "../assets/icons/ui/pause.svg";
import playSvg from "../assets/icons/ui/play.svg";
import failedSvg from "../assets/icons/ui/failed.svg";
import handSvg from "../assets/icons/ui/hand.svg";
import checkCircleSvg from "../assets/icons/ui/check-circle.svg";
import circleSvg from "../assets/icons/ui/circle.svg";
import copySvg from "../assets/icons/ui/copy.svg";
import mailSvg from "../assets/icons/ui/mail.svg";
import clockSvg from "../assets/icons/ui/clock.svg";
import trashSvg from "../assets/icons/ui/trash.svg";
import archiveSvg from "../assets/icons/ui/archive.svg";
import moreSvg from "../assets/icons/ui/more.svg";

const ICON_ASSETS = {
  agents: agentsSvg,
  user: userSvg,
  alert: alertSvg,
  file: fileSvg,
  stop: stopSvg,
  globe: globeSvg,
  grid: gridSvg,
  chat: chatSvg,
  bubble: bubbleSvg,
  tool: toolSvg,
  book: bookSvg,
  settings: settingsSvg,
  search: searchSvg,
  pin: pinSvg,
  lock: lockSvg,
  chevron: chevronSvg,
  chevronRight: chevronRightSvg,
  chevronUp: chevronUpSvg,
  right: rightSvg,
  barChart: barChartSvg,
  image: imageSvg,
  fileCode: fileCodeSvg,
  plus: plusSvg,
  layers: layersSvg,
  branch: branchSvg,
  folder: folderSvg,
  terminal: terminalSvg,
  command: commandSvg,
  refresh: refreshSvg,
  swap: swapSvg,
  panelLeft: panelLeftSvg,
  listView: listViewSvg,
  panelRight: panelRightSvg,
  panelBottom: panelBottomSvg,
  inbox: inboxSvg,
  sliders: slidersSvg,
  spark: sparkSvg,
  code: codeSvg,
  shield: shieldSvg,
  chip: chipSvg,
  reply: replySvg,
  clip: clipSvg,
  expand: expandSvg,
  eraser: eraserSvg,
  compact: compactSvg,
  send: sendSvg,
  arrowLeft: arrowLeftSvg,
  externalLink: externalLinkSvg,
  link: linkSvg,
  eye: eyeSvg,
  edit: editSvg,
  close: closeSvg,
  check: checkSvg,
  pause: pauseSvg,
  play: playSvg,
  failed: failedSvg,
  hand: handSvg,
  checkCircle: checkCircleSvg,
  circle: circleSvg,
  copy: copySvg,
  mail: mailSvg,
  clock: clockSvg,
  trash: trashSvg,
  archive: archiveSvg,
  more: moreSvg,
} satisfies Record<string, ImageAsset>;

export type IconName = keyof typeof ICON_ASSETS;

export function Icon(props: { name: IconName; size?: number; color?: string; class?: string }) {
  return (
    <Image
      src={ICON_ASSETS[props.name]}
      accessibilityElementsHidden
      class={props.class}
      style={{
        width: props.size ?? 16,
        height: props.size ?? 16,
        tintColor: props.color ?? token("muted-foreground"),
        objectFit: "contain",
        flexShrink: 0,
      }}
    />
  );
}
