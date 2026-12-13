# WayvrLiteMd3

A lightweight SteamVR (OpenVR) overlay for Wayland and X11 desktops, with a Material Design 3 interface.

WayvrLiteMd3 is a fork of [WayVR](https://github.com/wayvr-org/wayvr) (previously WlxOverlay-S). It differs from upstream in two ways:

- It is trimmed down to desktop screens, the keyboard and apps. It runs on SteamVR only; OpenXR, Monado and WiVRn are not supported.
- The overlay UI is rewritten with GPUI and follows Material Design 3.

It lets you access your desktop screens while in VR, and launch apps directly in VR, while having as little performance impact as possible on the game running alongside it.

The binary is `wayvr-lite-md3`. The config directory and the log file keep the upstream name, `wayvr`.

Please report problems with this fork in [its issue tracker](https://github.com/SayukiDev/WayvrLiteMd3/issues), not to the WayVR project.

## Setup

### Installation

The WayVR AppImage, AUR and Nix packages install upstream WayVR, not this fork. Take the AppImage or the Arch Linux package from this fork's [releases](https://github.com/SayukiDev/WayvrLiteMd3/releases), or build from source:

```
git clone https://github.com/SayukiDev/WayvrLiteMd3.git
cd WayvrLiteMd3
cargo build --release
```

The binary is `target/release/wayvr-lite-md3`. For the system packages a build needs, start from the upstream [Docs: Building from source](https://wayvr.org/docs/basics/building-from-source/).

On Arch Linux, build and install a package from the checkout instead:

```
cd packaging/arch
makepkg -si
```

The package is `wayvr-lite-md3-git`. It can be installed next to the upstream `wayvr` packages. The releases carry this package prebuilt.

### General Setup

1. Start SteamVR.
1. Run `wayvr-lite-md3`.

## First Start

**When the screen share pop-up appears, check your notifications or the terminal and select the screens in the order it requests.**

In case screens were selected in the wrong order:

- Go to Settings and press `Clear PipeWire tokens` and then `Restart software`
- Pay attention to your notifications, which tell you in which order to pick the screens.
- If notifications don't show, try starting WayVR from the terminal and look for instructions in there.

**SteamVR users**: WayVR no longer registers itself for auto-start, due to bugs in SteamVR. For now, you must start WayVR manually.

**Please continue reading the guide below.**

## Getting Started

### Working Set

The working set consists of all currently selected overlays: screens, mirrors, apps, keyboard, etc.

The working set appears in front of the headset when shown, and can be re-centered by hiding and showing again.

Show and hide the working set using:

- Non-vive controller: double-tap B or Y on the left controller.
- Vive controller: double-tap the menu button on the left controller (for SteamVR, the `showhide` binding must be bound)

Moving overlays: Grab + Joystick

Resizing overlays: Grab + Click + Joystick

### Pointer Modes AKA Laser Colors

Much of the functionality in WayVR depends on what color of laser is used to interact with a UI element. \
Using the default settings, there are 3 modes:

- Regular Mode: Blue laser
- Right-click Mode: Orange laser
- Middle-click Mode: Purple laser

Please see the bindings section below on how to activate these modes.

The guide here uses the colors for ease of getting started.

### Edit mode

Ways to enter Edit mode:
- Edit mode button on Watch face
- Taskbar (top of keyboard) hamburger menu
- Edit mode button on the title bar of WayVR apps (next to X button)

Edit mode lets you grab overlays and reposition them in yourset.

It's also possible to change overlay behavior and tweak your overlays in different way.

While in edit mode, try hovering over various overlays to see their options!

### The watch

Check your left wrist for the watch. The watch is the primary tool for controlling the app.

The top of the watch shows device batteries, and the bottom shows your overlay controls.

While in edit mode, the watch can also be grabbed and passed between your hands.

After grabbing, the watch will automatically attach to the hand that's opposite from the one that held it.

### The screens

Hovering a pointer over a screen will move the mouse. If more than one pointer is hovering over a screen, the pointer that was last used to click will take precedence.

The click type depends on the laser color:

- Blue laser: Left click
- Orange laser: Right click
- Purple laser: Middle click
- Stick up/down: Scroll wheel

### The keyboard

The keyboard sends keys to the screen or WayVR application with the most recent mouse interaction.

On top of the keyboard is the taskbar, which lists WayVR apps as well as screens and mirrors.

Typing

- Use the BLUE laser when typing regularly.
- While using the ORANGE laser, all keystrokes will have SHIFT applied.
- Purple laser is customizable via the settings, no modifier by default.

**Modifier Keys are sticky**. They will remain pressed until either:

- a non-modifier key is pressed
- the modifier is toggled off by clicking again
- the keyboard is hidden (including via show-hide)

### Default Bindings

![Index Controller Bindings](https://github.com/wayvr-org/wayvr/blob/guide/wlx-index.png)

![Touch Controller Bindings](https://github.com/wayvr-org/wayvr/blob/guide/wlx-oculus.png)

### Changing Bindings

- SteamVR: Simply change the bindings from the SteamVR bindings section. 
  - If WayVR doesn't show up on the list, select any other title and then press back on the top left. (SteamVR bug)

## Customization

For the config options, check the upstream [Docs: Configuration](https://wayvr.org/docs/basics/configuration/). Options for features this fork removed have no effect.

The upstream [Docs: Customization](https://wayvr.org/docs/basics/customization/) describe the upstream UI, not the GPUI one used here.

## Troubleshooting

When an error is detected, we often print tips for fixing it into the log file.

Logs will be at `/tmp/wayvr.log` for most distros.

Check the [upstream troubleshooting page](https://wayvr.org/docs/various/troubleshooting/) for tips.

## Known Issues

### Mouse movement is wrong

**If the mouse is moving on a completely different screen**, the screens were likely selected in the wrong order:

- Go to Settings and press `Clear PipeWire tokens` and then `Restart software`
- Pay attention to your notifications, which tell you in which order to pick the screens.
- If notifications don't show, try starting WayVR from the terminal and look for instructions in there.

**If the mouse is on the correct screen but moves in weird ways**, enter Edit Mode, hover the screen and under Mouse Fixes, select the mode that works.

COSMIC desktop:

- Due to limitations with COSMIC, the mouse can only move on a single display.

X11 users:

- Might be dealing with a [Phantom Monitor](https://wiki.archlinux.org/title/Xrandr#Disabling_phantom_monitor).
- DPI scaling is not supported and will mess with the mouse.
- Upright screens are not supported and will mess with the mouse.

### Screens or launched apps don't work when auto-started by SteamVR

SteamVR starts WayVR in the Steam runtime.

The easiest fix is to start WayVR separately. It's possible to start WayVR before starting SteamVR by passing `--wait`:
- `wayvr-lite-md3 --wait`

### X11 limitations

- X11 capture can generally seem slow. This is because zero-copy GPU capture is not supported on the general X11 desktop. Consider trying Wayland.
- DPI scaling is not supported and may cause the mouse to not follow the laser properly.
- Upright screens are not supported and can cause the mouse to not follow the laser properly.
- Screen changes (connecting/disconnecting a display, resolution changes, etc) are not handled at runtime. Restart the overlay for these to take effect.
