# Accessibility

## Overview

This page describes accessibility features present in the code and their known limits. It is not a conformance statement.

## Supported today

- **Screen readers:** Gnobbi is built with egui/eframe. AccessKit support is included in builds for every platform except Android, including iOS. Some controls, such as settings switches, expose labels and states. Actual screen-reader use has not been verified.
- **Keyboard:** Tab and Shift+Tab can move focus between controls when the focused control does not consume the key. With an account open, shortcuts include Command/Control+K for quick search and Command/Control+, for settings; availability depends on the current screen.
- **Appearance:** In Settings > Customize, choose System or one of four themes: Classic, Day, Dark and Night. Text size is configurable there too; it changes the interface zoom.
- **Motion:** On iOS, the app follows the system Reduce Motion setting for some animations, and it does not autoplay videos in the viewer while Reduce Motion is on.

## Not yet covered

- AccessKit is not enabled in the current Android configuration.
- There is no dedicated high-contrast theme. Contrast across the whole interface has not been verified.
- Screen-reader behavior, keyboard access and focus order across all screens, and layout at extreme zoom have not been verified end to end.

## How to report accessibility issues

Use the [GitHub bug report form](https://github.com/meska/gnobbi/issues/new?template=bug_report.yml). Include your platform, Gnobbi version or build, steps to reproduce, and any assistive technology involved. Remove private information from screenshots before attaching them.
