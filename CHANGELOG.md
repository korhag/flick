# Changelog

## [0.1.57] - 2026-12-24

### Fixed

- On Windows, **Open Folder** now opens File Explorer with the current image selected. If the image has moved, Flick opens its original folder when available.

## [0.1.56] - 2026-12-24

### Changed

- Double-click `scripts\install.cmd` to build and install Flick on Windows. Setup offers to download missing build tools and image and video support on the first run. PowerShell is no longer required.
- Setup checks that Flick starts before adding it to the Start menu and **Open with** for images. Your default apps stay the same.

### Fixed

- Installing from a fresh checkout now builds both Flick and its updater, even when the release folder is missing.

## [0.1.55] - 2026-12-23

### Added

- See the text box border from the first click. Drag its edges or corners to resize it while typing or after applying the label.
- Turn on **Word wrap** to fit text to the box width. Leave it off to keep each paragraph on one line. The box grows to fit the text.
- Apply bold, italic and underline to a whole label. Preview formatting, size and color while typing. The editing border stays out of exported images.

### Changed

- Press Enter for a new line, Ctrl+Enter or **Apply text** to finish, and Esc to cancel the text, formatting and box changes together.

## [0.1.54] - 2026-12-23

### Fixed

- The toolbar shows the selected annotation’s settings and applies edits immediately, even just after drawing. Future annotations remember only the settings you change.
- With Text active, click a label to select it, drag it to move it or double-click to edit its wording. Click empty space to add another label, even close to existing text after using a thick pen.
- Enlarging a label near an image edge now keeps it inside the image when it fits.

## [0.1.53] - 2026-12-22

### Added

- Preview text directly on the image as you type or edit a label. Press Enter to apply it or Esc to discard the changes.

## [0.1.52] - 2026-12-22

### Added

- Choose **Everything visible** or **Original image only** in the Move UI toolbar.
- Copy or cut a selected area with Ctrl+C or Ctrl+X. Ctrl+V pastes a movable copy at the pointer in the editor. Ctrl+Shift+C still copies the whole image.

### Fixed

- Moving or duplicating a selection now uses the visible pixels by default, including earlier edits and only the portions of annotations inside the box.

## [0.1.51] - 2026-12-18

### Fixed

- Check for newer local builds on the Linux welcome screen whenever Flick starts.

## [0.1.50] - 2026-12-18

### Added

- Fill rectangles and ellipses with the outline color or a custom color. Sample a fill from the image, adjust its opacity, or turn off the outline for a borderless highlight.
- Resize shapes and Move UI selections from the center of any edge or from any corner.

### Changed

- Keep drawing with your chosen tool after each mark, edit or undo. The eyedropper returns to that tool after sampling.
- Adjust the last mark with its handles while drawing. Color and width changes apply to new marks until you choose Select to edit an existing one.

## [0.1.49] - 2026-12-18

### Added

- Update Flick from the Windows welcome screen without opening a file first. When a newer local build is ready, choose **Update to v… & Restart** to use it now and on future launches.

### Changed

- The welcome screen and viewer check for updates every two seconds. You can still paste immediately with Ctrl+V, and Flick waits for pending pastes and unsaved edits before allowing a restart.

## [0.1.48] - 2026-12-18

### Added

- Press Ctrl+V or right-click and choose Paste Image to open a screenshot or a copied local image file. If you already have an image or edit open, it stays in its own window.
- Annotate pasted screenshots or press Ctrl+S to save them as PNG files. Flick keeps them in memory until you choose where to save.

### Changed

- Launch Flick without a file to choose Open or Paste Image. Ctrl+O opens the file picker from this screen.

## [0.1.47] - 2026-12-18

### Added

- Rearrange screenshots with Move UI. Click a button or panel to find its edges, or drag a selection, then move, resize or duplicate it. Adjust the automatic background fill, snap to nearby controls or nudge with the arrow keys.
- Bend arrows at their midpoints and double-click the shaft to add more bends.
- Undo and redo annotation edits with Ctrl+Z and Ctrl+Y. Use the new tool icons and keyboard shortcuts to switch tools.
- Copy the edited image to the clipboard with Ctrl+Shift+C.

### Changed

- Annotate images, edit text and confirm changes inside the viewer, including in fullscreen.
- Save a numbered PNG beside the original with Ctrl+S or choose a new destination with Ctrl+Shift+S. Copies saved in the current folder appear without rescanning it.

### Fixed

- Open folders and videos in their own views and prevent late image loads from changing the active view.
- Keep PNG orientation consistent across thumbnails, previews, annotation and saved rotations.
- Keep marks inside the image so the preview matches the exported result.

## [0.1.46] - 2026-12-10

### Added

- Start Flick in dark mode and switch between light and dark from the View menu.
- View images fullscreen with F11 and return to the window with Escape.
- Play a slideshow in a window or fullscreen with adjustable timing, ordered or shuffled playback, and looping.
- Update the installed Windows app from a newer release build in the project folder. The footer shows the running and available versions.

### Fixed

- Keep the selected thumbnail in sync when browsing images with the mouse wheel, arrow keys, or slideshow.

## [0.1.45] - 2026-12-10

### Added

- Run Flick on Windows and register it as an image viewer.

## [0.1.44] - 2026-11-16

### Changed

- Group and align the viewer toolbar controls, with separate rows for pending rotations and folder errors.

## [0.1.43] - 2026-11-16

### Added

- Close the annotation editor with a visible Cancel button or Escape; confirm before discarding unsaved marks.

## [0.1.42] - 2026-11-16

### Changed

- Open a visible animation frame for annotation without re-reading the source file.
- Reduce temporary memory use while preparing PNG images for annotation.

## [0.1.41] - 2026-11-16

### Added

- Play animated PNG images and annotate the frame visible when editing begins.

## [0.1.40] - 2026-11-16

### Added

- Play animated GIF and WebP images, and annotate the frame visible when editing begins.

## [0.1.39] - 2026-11-16

### Fixed

- Show and annotate the default frame of animated PNG files when the system image decoder cannot open the animation.

## [0.1.38] - 2026-11-16

### Fixed

- Retry image and thumbnail reads when file revision information arrives during loading, avoiding outdated cached previews.

## [0.1.37] - 2026-11-16

### Fixed

- Show folder-opening errors in a readable dialog instead of clipping the message in the viewer.

## [0.1.36] - 2026-11-16

### Fixed

- Start preloading newly discovered neighboring images when the current image finished loading before the folder listing.

## [0.1.35] - 2026-11-16

### Changed

- Keep useful nearby image preloads running when browsing, while canceling work for images that have moved out of range.

## [0.1.34] - 2026-11-15

### Fixed

- Offer to rebuild newer project versions when running the release build, using the matching build profile.
- Prevent the rebuild action from restarting Flick while rotations or other windows may contain unsaved edits.

## [0.1.33] - 2026-11-15

### Fixed

- Preserve the displayed orientation when saving rotated PNG images that contain EXIF orientation metadata.

## [0.1.32] - 2026-11-15

### Fixed

- Keep the loading message visible until a video is actually ready, including when a slow connection delays the first frame.
- Show a concise message when video playback fails, with diagnostic details available on hover.

## [0.1.31] - 2026-11-15

### Fixed

- Cancel outstanding folder, image, and video work when a viewer window closes, and release its video playback resources.

## [0.1.30] - 2026-11-15

### Fixed

- Show saved rotation copies in the filmstrip and folder grid without reopening the folder, including while discovery is still in progress.

## [0.1.29] - 2026-11-15

### Added

- Delete a selected annotation with Delete or Backspace.

### Fixed

- Show the selected annotation’s color, stroke width, and text size in the style controls before editing it.

## [0.1.28] - 2026-11-15

### Changed

- Slide the filmstrip to keep the current thumbnail visible, respecting the system animation setting and manual scrolling.

## [0.1.27] - 2026-11-15

### Fixed

- Avoid enlarging small images during loading, reducing memory use and texture upload work when browsing. Decode image data on cancellable background workers.

## [0.1.26] - 2026-11-15

### Fixed

- Offer a folder retry when an image read fails because its network connection was lost.
- Attempt to reconnect an unmounted remote folder when retrying, while retaining the current image.

## [0.1.25] - 2026-11-15

### Changed

- Merge discovered folder entries in batches with less repeated work, improving large mixed-media folder browsing.

## [0.1.24] - 2026-11-15

### Changed

- Render annotation exports in the background and show when saving is in progress.

### Fixed

- Keep the annotation window open while a save is running and retain the editable draft if rendering or writing fails.

## [0.1.23] - 2026-11-15

### Changed

- Prepare bounded rotation previews in the background and reuse them when the viewer or filmstrip refreshes. Full-resolution source data remains available for saving.

### Fixed

- Report animated PNGs as unsupported before creating a pending static rotation.

## [0.1.22] - 2026-11-15

### Added

- Open the selected thumbnails’ rotation menu with Shift+F10 when the filmstrip has focus.

## [0.1.21] - 2026-11-15

### Added

- Open folder paths and URIs directly in the media grid, with the first item selected as contents arrive.

### Fixed

- Allow retrying a folder that could not be opened before any images were discovered.

## [0.1.20] - 2026-11-15

### Changed

- Group rotation actions in a compact Rotate menu so editing controls fit narrower windows.
- Keep Enter and arrow keys available to open menus and focused controls.
- Keep annotation actions accessible on smaller windows.

### Fixed

- Keep the annotation and text-edit windows open until they are closed.
- Make Shift-click ranges and Ctrl-click selection visible and reliable.

## [0.1.19] - 2026-11-15

### Added

- Reuse private, revision-aware disk thumbnails with a 128 MiB size limit.

## [0.1.18] - 2026-11-15

### Changed

- Populate folder contents in cancellable batches while preserving the current image.
- Detect changed file metadata when a folder is listed and invalidate outdated memory previews.

### Added

- Show a retry action when folder discovery fails.

## [0.1.17] - 2026-11-15

### Added

- Browse the folder in an image and video grid, and play videos inside Flick.

## [0.1.16] - 2026-11-15

### Changed

- Improve zoom and panning in the viewer and annotation editor.
- Keep the displayed thumbnail in view and mark it separately from the selection.
- Select or clear filmstrip thumbnails with Ctrl+A and Escape.

## [0.1.15] - 2026-11-15

### Changed

- Load images and visible thumbnails asynchronously, preload nearby images, limit background work, and discard stale results.

## [0.1.14] - 2026-11-15

### Added

- Save annotations as a PNG copy or explicitly overwrite eligible PNG and JPEG images.

### Changed

- Reopen saved annotations in the viewer and check the source revision before overwriting.

## [0.1.13] - 2026-11-15

### Added

- Preview and apply image rotations with copy and replace options.

## [0.1.12] - 2026-11-15

### Changed

- Began the safe rotation and batch saving pipeline.

## [0.1.11] - 2026-11-15

### Added

- Add annotation tool selection, shape and line handles, an image eyedropper, and text editing.

## [0.1.10] - 2026-11-15

### Added

- Open an annotation editor with drawing tools and save a PNG copy.

## [0.1.9] - 2026-11-15

### Changed

- Began the image-coordinate drawing engine for the planned annotation editor.

## [0.1.8] - 2026-11-15

### Added

- Zoom images with Ctrl+scroll and return to fit with the Fit button or Ctrl+0.

## [0.1.7] - 2026-11-15

### Added

- Show the number of selected thumbnails when more than one is selected.

## [0.1.6] - 2026-11-15

### Changed

- Allow selecting multiple thumbnails while browsing images.

## [0.1.5] - 2026-11-15

### Added

- Open the image context menu with Shift+F10.

## [0.1.4] - 2026-11-15

### Changed

- Scroll horizontally through thumbnails with the mouse wheel over the filmstrip.

## [0.1.3] - 2026-11-15

### Added

- Resize and hide the thumbnail strip, with preferences saved between launches.

## [0.1.2] - 2026-11-15

### Added

- Show or hide the bottom strip with the thumbnail button or Ctrl+T.
- Display image previews in the bottom strip.

## [0.1.1] - 2026-11-15

### Added

- Show the running build's version in the viewer.
- Offer to rebuild and restart when the local project has a newer version.
- Scroll up or down over the image to browse the previous or next image.

## [0.1.0] - 2026-11-15

### Added

- Open images from a file chooser, the command line, or a registered desktop launcher.
- Browse folder images in natural filename order using the arrow keys or the bottom strip.
- Open the image's parent folder from the right-click menu.
