# Flick icons

- `flick-mark.svg` and `flick-mark.png` are the transparent Forward mark.
- `flick-mark-dark.svg` is the transparent mark for dark surfaces.
- `hicolor/scalable/apps/io.github.flick.Viewer.svg` is the full-color Linux launcher icon. The light tile keeps the navy frame visible on dark desktops.
- `hicolor/symbolic/apps/io.github.flick.Viewer-symbolic.svg` is the monochrome GTK icon.
- The numbered size directories contain full-color launcher PNGs at 16, 24, 32, 48, 64, 128, 256, and 512 pixels.

Install the `hicolor` tree under the XDG data directory's `icons` folder. The desktop entry in `data/flick.desktop` references the icon by name. Install it as `flick.desktop` in the XDG data directory's `applications` folder when packaging the binary.

From the Flick project directory, run `./scripts/install-icons.sh` to install
the icons for your desktop session. The script points the Flick menu entry
directly at the installed PNG and preserves the launch command and file
associations on an existing entry.
