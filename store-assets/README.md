# Google Play listing

[English (United States)](google-play/en-US) contains the title and descriptions for
the main store listing. Upload the icon and feature graphic from
[images](google-play/en-US/images). Each device size has five numbered screenshots
covering file transfers, clipboard sharing, battery status, notification replies
and Selo on other platforms.
The [alt text](google-play/en-US/alt-text.txt) is keyed by filename across sizes.
The [release notes](google-play/en-US/changelogs/default.txt) are for the first release.

| Play Console section | Screenshots | Dimensions |
| --- | --- | --- |
| Phone | [phoneScreenshots](google-play/en-US/images/phoneScreenshots) | 1080 × 1920 |
| 7-inch tablet | [sevenInchScreenshots](google-play/en-US/images/sevenInchScreenshots) | 1920 × 1080 |
| 10-inch tablet | [tenInchScreenshots](google-play/en-US/images/tenInchScreenshots) | 2560 × 1440 |

Run `node store-assets/check.mjs` from the repository root with Node 22 or later.
It checks [text limits](https://support.google.com/googleplay/android-developer/answer/9859152?hl=en),
[release notes](https://support.google.com/googleplay/android-developer/answer/9859348?hl=en),
PNG dimensions, color formats, file sizes and [Play preview asset requirements](https://support.google.com/googleplay/android-developer/answer/1078870?hl=en)
for the screenshot count and alt text. No installation is needed for these checks.

## Rebuild the graphics

The renderer uses Playwright only for local layout and PNG export. From the
repository root, run the following commands.

```sh
cd store-assets
npm install --no-save --no-package-lock playwright@1.66.1
./node_modules/.bin/playwright install --only-shell chromium
node render.mjs
node check.mjs
```

The square icon uses the Android launcher vectors. Google Play applies its own
[mask and shadow](https://developer.android.com/distribute/google-play/resources/icon-design-specifications).
The feature graphic uses the website’s Figtree font and document and clipboard
artwork.

The [sources](sources) are Android phone and landscape tablet captures with demo
devices. Both tablet sizes use the same landscape captures. The layout frames
the app area and leaves the status and navigation bars outside the frame.
The clipboard graphic quotes the sample text sent between devices. The battery
detail enlarges a row from the same capture. The notification slide pairs the
Android sharing dialog with a reply on Windows from the
[website’s desktop capture](../web/static/call.webp).
The fifth screenshot uses the [website’s artwork](../web/static) to show Selo
on Mac, Linux, Windows and iOS. Only the iOS app carries the Beta label.

When refreshing screenshots, use demo devices and keep pairing codes and
personal information out of view. On both devices, turn on dark theme and
choose **Blue** under **Wallpaper & style → Home screen → Colors → Other colors**.
Capture at 1080 × 2400 on the phone and
2560 × 1600 on the tablet. Check that the battery detail still points at the
right row and the insets leave the relevant controls visible before committing.
