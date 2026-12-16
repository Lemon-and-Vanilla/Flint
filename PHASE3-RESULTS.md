# Phase 3 results: make it yours

Everything you picked for Phase 3 is in Flint now. All of it is in **Menu › Settings › Appearance** and changes the moment you click, in every open window. Speed is unchanged: the window still appears in about **30 ms**, whether the tabs are on top or on the side.

## What's new

| Feature | Where | What it does |
|---|---|---|
| Tabs on the side | Settings › Where the tabs go, or **Ctrl+Shift+,**, or right-click a tab | Moves the tabs into a list down the left. The address bar moves up into the title bar, so pages get the full height. Pinned tabs become small tiles at the top of the list. Scroll the list with the mouse wheel and drag tabs up or down to reorder them. Double-click an empty part of the list to open a new tab. |
| Collapse the side list | The button at the top of the list, or right-click the list | Shrinks the list to icons only. |
| Light or dark | Settings › Light or dark | Like Windows (the default), always Light, or always Dark. Websites that offer a dark look follow your choice, and so do Flint's own pages and menus. |
| Themes | Settings › Theme | Default (the Windows 11 glass look), Midnight (pure black), and five tinted themes: Slate, Forest, Plum, Ember and Rose. Each works in light and dark. |
| Accent color | Settings › Accent color | Windows' own accent (the default), eight ready-made colors including a Flint orange, or any color you pick. It's used for the address-bar focus ring, the bookmark star, buttons and switches. |
| Compact size | Settings › Size of tabs and toolbar | Shorter tabs, toolbar and bookmarks bar, so pages get a bit more room. |
| Toolbar buttons | Settings › Toolbar buttons | Switch off any of Forward, Reload, the bookmark star, the passwords key, the ad blocker shield and Downloads. Their shortcuts still work. |
| Window buttons | Top-right corner | Minimize, maximize and close are now drawn by Flint and light up whenever you point at them, maximized or not (close turns red). Windows 11 Snap Layouts still appears when you rest on maximize. |

## Tested
- Every setting above was switched in a test copy, and each change showed up straight away: tabs on top and on the side, collapsed list, light and dark, Ember theme with the Flint orange accent, compact size, hiding Forward, the shield and the star.
- Side tabs with 31 tabs (3 pinned): pinned tiles, divider, scrolling to the end, clicking a tab, and dragging a tab two places down all worked.
- A private window with side tabs shows the Private badge next to the window buttons.
- Window buttons: highlights on hover in normal and maximized windows, clicks minimize and maximize, Snap Layouts appears.
- Startup: about 30 ms to show the window with tabs on top, about 28 ms with tabs on the side. The automated tests pass.

## Left out
- "Ultra-minimal" mode (address bar only on demand), which you didn't pick.
- Changing keyboard shortcuts. Only the toolbar can be customized for now.
- When the side list is collapsed, pointing at a tab doesn't show its name yet. The window title shows the current tab's name.
