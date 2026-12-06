import { type SettingSection } from "./types";
import type { SettingsPane } from "../../../state/settings/settingsWindows";
import { keyText } from "../../../state/commands/keyText";
import { splitViewAvailable } from "../../../state/splits/splits";

export const shortcutRows = {
  shortcuts: [
    {
      section: "Keyboard",
      rows: {
        menuCommands: {
          title: "Keyboard shortcuts",
          keywords: ["shortcuts", "keyboard shortcuts", "hotkeys", "keybindings", "remap", "menu shortcuts", "customize keyboard shortcuts", "mouse button", "middle click", "mouse shortcut", "side button"],
        },
        extensionShortcuts: {
          title: "Extension commands",
          description: "Shortcuts that extensions add.",
          keywords: ["hotkeys", "extension shortcuts"],
        },
        undoReopensClosedTab: {
          title: `${keyText("⌘Z")} reopens closed tabs`,
          explained: true,
          description: `Outside text fields, ${keyText("⌘Z")} also undoes moving, pinning and filing tabs, and ${keyText("⇧⌘Z")} redoes. In a text field, ${keyText("⌘Z")} still undoes typing.`,
          keywords: ["undo", "undo close tab", "reopen", "restore tab", "arc", "cmd z"],
        },
      },
    },
    {
      section: "Clicks",
      rows: {
        peekModifier: {
          title: "Peek a link with",
          description: "Opens the link in a preview over the page.",
          keywords: ["peek", "preview", "shift click", "option click", "arc"],
        },
        splitLinkModifier: {
          title: "Open a link in split view with",
          description: "Opens the link in a pane beside the page.",
          keywords: ["split view", "split screen", "side by side", "option click", "alt click", "option shift click", "download", "dia"],
          shown: () => splitViewAvailable,
        },
        cmdClickCreatesTabGroup: {
          title: `${keyText("⌘")}-clicking links creates tab groups`,
          explained: true,
          description: "Puts the link's background tab in a tab group with the page you clicked it on.",
          keywords: ["command click", "cmd click", "control click", "ctrl click", "tab group", "auto group", "automatic grouping", "group tabs", "nested tabs", "background tab"],
        },
        optShiftClickOpensInGroup: {
          title: `${keyText("⌥⇧")}-click opens tab in group`,
          explained: true,
          description: "Opens the tab in a group with the current tab.",
          keywords: ["option shift click", "split"],
        },
      },
    },
  ],
} satisfies Pick<Record<SettingsPane, SettingSection[]>, "shortcuts">;
