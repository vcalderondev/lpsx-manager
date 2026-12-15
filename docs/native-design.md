# Native manager design

The native manager should feel like the desktop companion to LPSX, not a browser
admin page inside a desktop window. It follows the LPSX design guidelines
(<https://github.com/vcalderondev/lpsx-design>) and adapts them to a mouse,
keyboard and a large desktop canvas.

## Direction: night glass

- **The game is the hero.** Cover art carries the screen: tiles float directly
  on the canvas with soft shadows, and the selected game's cover is the visual
  anchor of the editor. There is no photographic background competing with it.
- **A quiet canvas.** The background is a deep navy gradient with a slight blue
  lift at the top right. It gives glass depth without turning the manager into a
  busy dashboard or a blurred album cover.
- **Glass, not boxes.** Cards, tabs, chips and search fields are white tints with
  a hairline edge. Major surfaces have a soft shadow and a deep-navy translucent
  fill, so the canvas shows through without hurting contrast. The palette uses
  the guidelines' navy-black, white and one blue accent.
- **Quiet chrome.** The sidebar keeps its compact stick card and pinned footer;
  the current section gets a glass pill with a blue rail. Platform tabs are a
  quiet shelf: tabs are text until hovered, the selected tab is glass with a
  brighter edge and a small blue underline instead of a solid white web pill.
  Cover tiles float on the canvas with a shadow; the selected tile gets the
  white focus ring.
- **One accent.** Blue marks current state (nav rail, active tab underline,
  progress). Red remains reserved for destructive actions, green for success.
- **Readable type.** Outfit at the existing hierarchy, with a larger native title
  (40 px) for the open stick and 32 px screen titles. Important text sits on the
  dark canvas or on a glass surface, never over saturated art.
- **Cheap depth.** The canvas gradient and hairline shadows are ordinary egui
  meshes and rounded rectangles; no full-screen blur pass and no extra decode on
  the UI thread.

## Already implemented

- Navy-black canvas with a subtle four-corner gradient.
- Glass frames, selected glass tab with accent underline, search field, nav rail
  with a blue current-section rail, floating cover tiles and stacked shadows.
- The pinned sidebar footer and compact stick card.

The next design passes can give the editor a larger cover hero, add calm hover
transitions and empty-state art to the secondary views, and keep testing at
smaller window sizes. These are improvements to the direction, not a return to
the website's layout.
