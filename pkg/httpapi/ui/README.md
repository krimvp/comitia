# Inspector assets

The Rust binary serves the [conversation inspector](../../../docs/inspector.md)
at `/ui/`. It includes the page, scripts, styles and fonts. Keep assets in this
directory so the compatibility tests can copy the full set.

## Fonts and color

The inspector shares its base colors and IBM Plex fonts with the landing page.
Both follow the system light or dark setting. System fonts supply characters
outside the Latin1 subset.

The four WOFF2 files match the [site copies](../../../site/assets/fonts/).
They come from IBM's `@ibm/plex-sans` 1.1.0 and `@ibm/plex-mono` 2.5.0
under the [SIL Open Font License 1.1](OFL.txt). Serve them locally.

## Check a change

Follow the [browser test instructions](../../../CONTRIBUTING.md#test).
The [tests](../ui-tests/) check that fonts load locally, text meets WCAG AA
contrast in both themes and controls stay usable as messages arrive.
