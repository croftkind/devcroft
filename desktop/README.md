# Devcroft Next desktop

`App.tsx` opens a native NSH workspace preview with sample conversations and
inspector data. Workspaces created from the switcher, task status, drafts, and
submitted messages are held in memory and reset when the app relaunches.

From this directory, run `mise exec -- nsh run` to see the UI. The **Host tools**
button opens the host connection screen and the existing workspace and workbench
views. Use the launch and package tasks from the [repository root](../README.md)
to build the matching host alongside the desktop.
